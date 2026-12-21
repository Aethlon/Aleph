import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import { AnimatePresence, motion, useDragControls, useReducedMotion } from 'framer-motion';
import { openUrl } from '@tauri-apps/plugin-opener';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  CaretDownIcon as ArrowDown01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  MagnifyingGlassIcon as Search01Icon,
  ArrowSquareOutIcon as ArrowSquareOut01Icon,
  StarIcon,
  SquaresFourIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { FONTS } from '../../../components/agentic/constants';
import { Popover, PopoverContent, PopoverTrigger } from '../../../components/ui/popover';
import {
  dedupeOpenCodeModels,
  describeModelProviderError,
  filterModelsForProvider,
  invalidateProviderModelCatalog,
  noteModelCatalogError,
  OPENCODE_FREE_MODELS_HINT,
  OPENCODE_GO_PROVIDER,
  OPENCODE_PROVIDER_DOCS_URL,
  OPENCODE_ZEN_PROVIDER,
  providerIsUsable,
  providerList,
  providerListModels,
  providerModelCatalogRevision,
  providerSetModel,
  unsupportedModelReason,
  unsupportedModelRouteLabel,
  type ModelProviderIssue,
  type ProviderInfo,
} from '../../../lib/api/providers';
import { type ProviderModelInfo } from '../../../lib/providerModels';
import { ProviderMark } from '../../../components/settings/ProviderMark';
import { describeProviderStatus } from '../../../components/settings/providerStatus';
import { requestSettingsTab } from '../../../components/settings/settingsNav';
import { useAgentWindowStore } from '../../../agent-window/agentStore';
import { useNarrowRail } from '../../../agent-window/layout';
import { normalizeFavouriteModels, useAgentPrefs } from '../../../agent-window/prefs';
import './model-picker.css';

// --- Shared transitions (used across the composer surface) ------------------

import { snap, smooth } from './transitions';

export { snap, smooth };

const LABELS: Record<string, string> = {
  openai: 'OpenAI',
  anthropic: 'Anthropic',
  deepseek: 'DeepSeek',
  gemini: 'Gemini',
  opencode: 'OpenCode',
  'opencode-go': 'OpenCode Go',
  custom: 'Custom API',
  grok: 'xAI',
  kimi: 'Kimi',
  'kimi-code': 'Kimi Code',
  glm: 'GLM',
  'glm-coding': 'GLM Coding Plan',
  'zai-coding': 'Z.AI Coding Plan',
  commandcode: 'Command Code',
  fireworks: 'Fireworks AI',
  'github-copilot': 'GitHub Copilot',
  mimo: 'MiMo',
};

function labelFor(provider: string): string {
  return LABELS[provider] ?? provider;
}

/** Thin animated dot used to mark the active dropdown item. */
export function ActiveDot() {
  return (
    <motion.span
      layoutId="persona-active-dot"
      aria-hidden
      style={{
        display: 'inline-block',
        width: 4,
        height: 4,
        borderRadius: 'var(--radius-circle)',
        background: 'var(--text-muted)',
        flexShrink: 0,
      }}
    />
  );
}


function contextLabel(context: number | undefined): string | null {
  if (!context) return null;
  if (context >= 1_000_000) return `${Math.round(context / 100_000) / 10}M`;
  if (context >= 1_000) return `${Math.round(context / 1000)}K`;
  return String(context);
}

interface ModelRow {
  provider: string;
  providerLabel: string;
  model: ProviderModelInfo;
  /** Other OpenCode provider that also lists this free model, when deduped. */
  alsoOn?: string;
}

function alsoOnLabel(provider: string): string {
  if (provider === OPENCODE_ZEN_PROVIDER) return 'also on Zen';
  if (provider === OPENCODE_GO_PROVIDER) return 'also on Go';
  return `also on ${labelFor(provider)}`;
}

interface RowUnavailable {
  /** Heading of the collapsed group this row belongs to. */
  group: string;
  /** One-line, user-facing reason. Never raw provider text. */
  reason: string;
}

/**
 * Why a row cannot run here, or `undefined`. Only the wire protocols the
 * provider publishes decide this: a model is never excluded for its price (an
 * unknown price is not a reason) or for which OpenCode provider lists it.
 * Unsupported rows are never hidden silently - they are grouped with a reason
 * and kept non-selectable.
 */
function rowUnavailable(row: ModelRow): RowUnavailable | undefined {
  const routeReason = unsupportedModelReason(row.model);
  if (!routeReason) return undefined;
  return {
    group: unsupportedModelRouteLabel(row.model) ?? 'unknown API',
    reason: routeReason,
  };
}

function rowBlockReason(row: ModelRow): string | undefined {
  return rowUnavailable(row)?.reason;
}

/** Stable identity for a pinned model row. */
function favouriteKey(row: ModelRow): string {
  return `${row.provider}:${row.model.id}`.toLowerCase();
}

/** Last models picked per provider, most recent first. */
const RECENT_STORAGE_KEY = 'haru:model-picker-recent';
const RECENT_LIMIT = 3;

type RecentModels = Record<string, string[]>;

function readRecentModels(): RecentModels {
  try {
    const raw = window.localStorage.getItem(RECENT_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return {};
    const recent: RecentModels = {};
    for (const [provider, ids] of Object.entries(parsed as Record<string, unknown>)) {
      if (!Array.isArray(ids)) continue;
      recent[provider] = ids
        .filter((id): id is string => typeof id === 'string')
        .slice(0, RECENT_LIMIT);
    }
    return recent;
  } catch {
    return {};
  }
}

function writeRecentModels(recent: RecentModels): void {
  try {
    window.localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(recent));
  } catch {
    // Storage unavailable (private mode, quota): recency just stays in memory.
  }
}

interface ProviderModelsResult {
  models: ProviderModelInfo[];
  error: string | null;
  issue: ModelProviderIssue | null;
  /** Time of the fetch that produced this result; 0 when it failed. */
  syncedAt: number;
}

const MODEL_CACHE = new Map<string, { at: number; result: ProviderModelsResult }>();
const MODEL_TTL_MS = 60_000;
/** Unsupported rows shown per page inside the collapsed section. */
const UNSUPPORTED_PAGE_SIZE = 20;

async function modelsFor(provider: string, force = false): Promise<ProviderModelsResult> {
  const key = `${provider}:${providerModelCatalogRevision()}`;
  const hit = MODEL_CACHE.get(key);
  if (!force && hit && Date.now() - hit.at < MODEL_TTL_MS) return hit.result;
  const response = await providerListModels(provider, { force });
  // A blocked credential or a failed read never offers rows; only a real list
  // (live) or the backend's deliberate preset response does.
  const listed =
    response?.source === 'unavailable' || response?.source === 'error'
      ? []
      : response?.models ?? [];
  const issue = describeModelProviderError(provider, response?.error);
  // The catalog still lists a retired id: drop it once so it cannot reappear.
  if (noteModelCatalogError(provider, response?.error)) {
    invalidateProviderModelCatalog(provider);
  }
  const result: ProviderModelsResult = {
    // A plan gate means this provider cannot run anything: do not keep
    // offering rows (or presets) behind an inactive subscription.
    models:
      issue?.kind === 'go-entitlement' ? [] : filterModelsForProvider(provider, listed),
    error: response?.error ?? null,
    issue,
    // Only a fresh, error-free read counts as a successful sync; an error or
    // a blocked credential leaves the previous time untouched.
    syncedAt:
      response &&
      response.source !== 'error' &&
      response.source !== 'unavailable' &&
      !response.error &&
      issue?.kind !== 'go-entitlement'
        ? Date.now()
        : 0,
  };
  MODEL_CACHE.set(key, { at: Date.now(), result });
  return result;
}

/** HH:MM in the user's own locale clock, for the sync indicator. */
function syncClock(ts: number): string {
  const date = new Date(ts);
  return `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;
}

function openProviderSettings() {
  requestSettingsTab('providers');
  useAgentWindowStore.getState().setSettingsOpen(true);
  window.dispatchEvent(new CustomEvent('haru:open-settings'));
}

// --- Component --------------------------------------------------------------

export interface ModelPickerProps {
  /** Smaller chrome for tight surfaces; chat usage stays default (verbatim). */
  compact?: boolean;
  /** Kept for callers; the unified trigger always shows the selected model. */
  hideProviderLabel?: boolean;
  /**
   * Bump to open the picker from outside (for example the composer's
   * "Choose a vision model" action). Only a change opens it.
   */
  openSignal?: number;
}

export default function ModelPicker({ compact = false, openSignal }: ModelPickerProps) {
  const profile = useStore((s) => s.profile);
  const setProfile = useStore((s) => s.setProfile);

  const favouriteModels = useAgentPrefs((s) => s.favouriteModels);
  const toggleFavouriteModel = useAgentPrefs((s) => s.toggleFavouriteModel);
  const favourites = useMemo(
    () => new Set(normalizeFavouriteModels(favouriteModels)),
    [favouriteModels],
  );

  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [blocked, setBlocked] = useState<ProviderInfo[]>([]);
  const [rows, setRows] = useState<ModelRow[]>([]);
  const [modelIssues, setModelIssues] = useState<ModelProviderIssue[]>([]);
  const [freeSignInNeeded, setFreeSignInNeeded] = useState(false);
  const [unsupportedOpen, setUnsupportedOpen] = useState(false);
  const [unsupportedLimit, setUnsupportedLimit] = useState(UNSUPPORTED_PAGE_SIZE);
  const [providerFilter, setProviderFilter] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [lastSyncedAt, setLastSyncedAt] = useState(0);
  const [recentModels, setRecentModels] = useState<RecentModels>(() => readRecentModels());
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const activeRef = useRef<HTMLButtonElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const loadedRef = useRef(false);
  const loadSeq = useRef(0);
  const listId = useId();
  // Narrow (phone) widths render the same picker body in a bottom sheet
  // instead of the anchored popover; wide widths keep the popover exactly.
  const narrow = useNarrowRail();
  const reduceMotion = useReducedMotion() ?? false;
  const sheetDragControls = useDragControls();

  const currentProviderId = profile?.aiEditApiProvider || 'openai';
  const selectedRow = useMemo(
    () => rows.find((row) => row.provider === currentProviderId && row.model.id === profile?.aiModel),
    [rows, currentProviderId, profile?.aiModel],
  );

  const load = useCallback(async (force = false) => {
    const seq = ++loadSeq.current;
    setLoading(true);
    try {
      const stored = await providerList();
      if (seq !== loadSeq.current) return;
      const blockedRows = stored.filter((row) => row.has_key && !providerIsUsable(row));
      const blockedIds = new Set(blockedRows.map((row) => row.provider));
      let list = stored.filter(providerIsUsable);
      if (list.length === 0 && profile?.aiEditApiKey?.trim() && !blockedIds.has(currentProviderId)) {
        list = [{
          provider: currentProviderId,
          has_key: true,
          base_url: null,
          model: profile?.aiModel ?? null,
          availability: 'available' as const,
        }];
      }
      if (!list.some((row) => row.provider === currentProviderId) && !blockedIds.has(currentProviderId)) {
        const hasProfileKey = !!profile?.aiEditApiKey?.trim();
        if (hasProfileKey) {
          list = [{
            provider: currentProviderId,
            has_key: true,
            base_url: null,
            model: profile?.aiModel ?? null,
            availability: 'available' as const,
          }, ...list];
        }
      }
      const priority = (provider: string) =>
        provider === 'opencode-go' ? 0 : provider === 'opencode' ? 1 : 2;
      list = [...list].sort((a, b) => priority(a.provider) - priority(b.provider));

      const settled = await Promise.allSettled(
        list.map(async (row) => ({
          provider: row.provider,
          result: await modelsFor(row.provider, force),
        })),
      );
      if (seq !== loadSeq.current) return;
      const next: ModelRow[] = [];
      const issues: ModelProviderIssue[] = [];
      const entitlementProviders = new Set<string>();
      let lastSync = 0;
      let syncComplete = settled.length > 0;
      for (const result of settled) {
        if (result.status !== 'fulfilled') {
          syncComplete = false;
          continue;
        }
        const { provider, result: models } = result.value;
        lastSync = Math.max(lastSync, models.syncedAt);
        // Any failed or cached provider means this was not a full fresh sync.
        if (models.syncedAt === 0) syncComplete = false;
        for (const model of models.models) {
          next.push({ provider, providerLabel: labelFor(provider), model });
        }
        if (models.issue?.kind === 'go-entitlement') entitlementProviders.add(provider);
        const issue = models.issue;
        if (
          issue &&
          !issues.some(
            (seen) =>
              seen.kind === issue.kind &&
              seen.text === issue.text &&
              seen.replacement === issue.replacement,
          )
        ) {
          issues.push(issue);
        }
      }
      // A provider whose plan just rejected a request is blocked for this
      // session even if the stored availability row is still optimistic.
      const blockedNow = [...blockedRows];
      for (const provider of entitlementProviders) {
        if (blockedIds.has(provider)) continue;
        blockedNow.push({
          provider,
          has_key: true,
          base_url: null,
          model: null,
          availability: 'models_unavailable',
          availability_reason: 'plan_upgrade_required',
        });
      }
      const zenConnected = list.some(
        (row) => row.provider === OPENCODE_ZEN_PROVIDER && row.has_key,
      );
      // Both OpenCode providers can list the same free model. Keep the copy
      // that can actually run (supported protocol + authenticated provider),
      // preferring Go when both run; the kept row carries an `also on …`
      // hint instead of dropping the other silently. Only a model both list
      // as free is merged - an unknown price keeps both rows.
      const deduped = dedupeOpenCodeModels(next, list);
      setBlocked(blockedNow);
      setRows(deduped);
      setModelIssues(issues);
      setFreeSignInNeeded(
        !zenConnected && issues.some((issue) => issue.kind === 'go-entitlement'),
      );
      // Never move the indicator backwards, and never advance it unless every
      // provider produced a fresh, error-free list (a cache hit carries its
      // original time; a failure carries 0).
      if (syncComplete && lastSync > 0) {
        setLastSyncedAt((current) => Math.max(current, lastSync));
      }
      loadedRef.current = true;
    } catch {
      if (seq !== loadSeq.current) return;
      setBlocked([]);
      setRows([]);
      setModelIssues([]);
      setFreeSignInNeeded(false);
    } finally {
      if (seq === loadSeq.current) setLoading(false);
    }
  }, [currentProviderId, profile?.aiEditApiKey, profile?.aiModel]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    // Credentials changed: bypass the picker's own model cache.
    const handler = () => { void load(true); };
    window.addEventListener('haru:provider-models-invalidated', handler);
    return () => window.removeEventListener('haru:provider-models-invalidated', handler);
  }, [load]);

  // External open request (composer vision warning). A change opens the same
  // popover the trigger owns; no second picker is mounted.
  const lastOpenSignal = useRef(openSignal ?? 0);
  useEffect(() => {
    if (openSignal === undefined || openSignal === lastOpenSignal.current) return;
    lastOpenSignal.current = openSignal;
    setOpen(true);
  }, [openSignal]);

  const openedOnce = useRef(false);
  useEffect(() => {
    if (!open) {
      openedOnce.current = false;
      return;
    }
    // Reset the panel only on the closed -> open transition. `load` changes
    // identity when the selection changes (a replacement switch keeps the popover
    // open), and that must not wipe the search or steal focus.
    if (!openedOnce.current) {
      openedOnce.current = true;
      setQuery('');
      setProviderFilter(null);
      setUnsupportedOpen(false);
      setUnsupportedLimit(UNSUPPORTED_PAGE_SIZE);
      const frame = window.requestAnimationFrame(() => searchRef.current?.focus());
      void load();
      return () => window.cancelAnimationFrame(frame);
    }
    void load();
  }, [open, load]);

  const persist = useCallback((patch: {
    provider?: string;
    model?: string;
    thinkingMode?: string;
    thinkingLevel?: string;
  }) => {
    const current = useStore.getState().profile;
    const provider = patch.provider ?? current?.aiEditApiProvider ?? 'openai';
    const detail = {
      model: patch.model ?? current?.aiModel,
      thinkingMode: patch.thinkingMode ?? current?.aiThinkingMode,
      thinkingLevel: patch.thinkingLevel ?? current?.aiThinkingLevel,
    };
    setProfile({
      aiEditApiProvider: provider,
      aiModel: detail.model,
      aiThinkingMode: detail.thinkingMode,
      aiThinkingLevel: detail.thinkingLevel,
    });
    window.dispatchEvent(new CustomEvent('haru:model-changed', { detail }));
    // Model-only save: never touch the provider's API key or base URL.
    providerSetModel(provider, detail.model, detail.thinkingMode, detail.thinkingLevel).catch(() => {});
  }, [setProfile]);

  const recordRecent = useCallback((provider: string, modelId: string) => {
    setRecentModels((previous) => {
      const ids = [modelId, ...(previous[provider] ?? [])].filter(
        (id, index, all) => all.indexOf(id) === index,
      );
      const next = { ...previous, [provider]: ids.slice(0, RECENT_LIMIT) };
      writeRecentModels(next);
      return next;
    });
  }, []);

  const choose = useCallback((row: ModelRow | undefined, close = true) => {
    // An unsupported-route row is listed in the collapsed section so the
    // reason can be read, but it is never selectable.
    if (!row || rowBlockReason(row)) return;
    const levels = (row.model.thinking_levels ?? []).filter((l) => l !== 'none' && l !== 'off' && l !== 'on');
    const currentLevel = useStore.getState().profile?.aiThinkingLevel;
    const nextLevel = !row.model.supports_thinking
      ? undefined
      : levels.length > 0
        ? (levels.includes(currentLevel ?? '') ? currentLevel : levels[0])
        : currentLevel;
    persist({
      provider: row.provider,
      model: row.model.id,
      thinkingMode: row.model.supports_thinking ? (nextLevel ? 'on' : 'off') : 'off',
      thinkingLevel: nextLevel,
    });
    // Only a pick the person made from the list counts as recent; the
    // automatic first-model selection on mount must not seed the group.
    if (close) recordRecent(row.provider, row.model.id);
    if (close) {
      setOpen(false);
      setQuery('');
      window.requestAnimationFrame(() => triggerRef.current?.focus());
    }
  }, [persist, recordRecent]);

  // With no selection yet, start on the first usable model of the first provider.
  useEffect(() => {
    if (loadedRef.current || loading || rows.length === 0) return;
    const hasCurrent = rows.some((row) => row.provider === currentProviderId);
    if (
      hasCurrent &&
      profile?.aiModel &&
      rows.some((row) => row.provider === currentProviderId && row.model.id === profile.aiModel)
    ) {
      return;
    }
    const first =
      (hasCurrent
        ? rows.find(
            (row) =>
              row.provider === currentProviderId && !rowBlockReason(row),
          )
        : undefined) ?? rows.find((row) => !rowBlockReason(row));
    if (first) choose(first, false);
  }, [rows, loading, profile?.aiModel, currentProviderId, choose]);

  const filtered = useMemo(() => {
    const byProvider = providerFilter
      ? rows.filter((row) => row.provider === providerFilter)
      : rows;
    const needle = query.trim().toLowerCase();
    if (!needle) return byProvider;
    return rows.filter((row) =>
      `${row.model.name ?? ''} ${row.model.id} ${row.providerLabel}`
        .toLowerCase()
        .includes(needle),
    );
  }, [rows, query, providerFilter]);

  // The provider rail lists only providers that actually published a model.
  const railProviders = useMemo(() => {
    const counts = new Map<string, number>();
    for (const row of rows) {
      counts.set(row.provider, (counts.get(row.provider) ?? 0) + Number(!rowBlockReason(row)));
    }
    return [...counts];
  }, [rows]);

  // Usable models are ordered Recent-first below. Unsupported-route
  // models are partitioned out entirely: they render only inside the one
  // collapsed section at the bottom, grouped by route/reason.
  const usableRows = useMemo(
    () => filtered.filter((row) => !rowBlockReason(row)),
    [filtered],
  );
  const unsupportedRows = useMemo(
    () => filtered.filter((row) => rowBlockReason(row)),
    [filtered],
  );
  // Recent leads the list: the last few models picked for the provider in
  // view (the filtered provider, or the current provider when unfiltered),
  // in pick order. They are lifted out of All models so a row never appears
  // twice in one list.
  const recentRowsForFilter = useMemo(() => {
    const provider = providerFilter ?? currentProviderId;
    const recent: ModelRow[] = [];
    for (const id of (recentModels[provider] ?? []).slice(0, RECENT_LIMIT)) {
      const row = usableRows.find(
        (candidate) => candidate.provider === provider && candidate.model.id === id,
      );
      if (row && !favourites.has(favouriteKey(row))) recent.push(row);
    }
    return recent;
  }, [usableRows, recentModels, providerFilter, currentProviderId, favourites]);
  const favouriteRows = useMemo(
    () => usableRows.filter((row) => favourites.has(favouriteKey(row))),
    [usableRows, favourites],
  );
  const restRows = useMemo(
    () => usableRows.filter((row) => !favourites.has(favouriteKey(row)) && !recentRowsForFilter.includes(row)),
    [usableRows, favourites, recentRowsForFilter],
  );
  const flatRows = useMemo(
    () => [...favouriteRows, ...recentRowsForFilter, ...restRows],
    [favouriteRows, recentRowsForFilter, restRows],
  );

  useEffect(() => {
    if (!open) return;
    setActive(!query.trim() && !providerFilter && selectedRow
      ? Math.max(0, flatRows.indexOf(selectedRow)) : 0);
  }, [open, flatRows, selectedRow, query, providerFilter]);

  function browseProvider(provider: string | null) {
    setQuery('');
    setProviderFilter(provider);
    setUnsupportedOpen(false);
    setUnsupportedLimit(UNSUPPORTED_PAGE_SIZE);
    searchRef.current?.focus();
  }

  const unsupportedGroups = useMemo(() => {
    const byReason = new Map<
      string,
      { key: string; label: string; reason: string; rows: ModelRow[] }
    >();
    for (const row of unsupportedRows) {
      const unavailable = rowUnavailable(row);
      if (!unavailable) continue;
      const label = unavailable.group;
      const existing = byReason.get(label);
      if (existing) {
        existing.rows.push(row);
      } else {
        byReason.set(label, {
          key: label,
          label,
          reason: unavailable.reason,
          rows: [row],
        });
      }
    }
    return [...byReason.values()];
  }, [unsupportedRows]);

  // Bound the expanded section: reveal one page of unsupported rows at a
  // time across the reason groups, in group order.
  const visibleUnsupportedGroups = useMemo(() => {
    let remaining = unsupportedLimit;
    return unsupportedGroups.map((group) => {
      const visible = group.rows.slice(0, Math.max(0, remaining));
      remaining -= visible.length;
      return { ...group, visibleRows: visible };
    });
  }, [unsupportedGroups, unsupportedLimit]);

  const hiddenUnsupportedCount =
    unsupportedRows.length -
    visibleUnsupportedGroups.reduce((sum, group) => sum + group.visibleRows.length, 0);

  // A new search or provider filter starts at the top of the list instead of
  // keeping the previous scroll offset (the popover height itself is fixed,
  // so switching providers never resizes it).
  useEffect(() => {
    if (listRef.current) listRef.current.scrollTop = 0;
  }, [providerFilter, query]);

  useEffect(() => {
    // A search that matches unsupported models surfaces them (labelled, at
    // the bottom) instead of hiding the match behind the collapsed section;
    // clearing the search collapses the section again. Each new search
    // restarts the bounded paging.
    setUnsupportedOpen(query.trim() !== '');
    setUnsupportedLimit(UNSUPPORTED_PAGE_SIZE);
  }, [query]);

  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => {
      activeRef.current?.scrollIntoView?.({ block: 'nearest' });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [active, open, flatRows.length]);

  const close = (restoreFocus = true) => {
    setOpen(false);
    setQuery('');
    setUnsupportedOpen(false);
    setUnsupportedLimit(UNSUPPORTED_PAGE_SIZE);
    if (restoreFocus) window.requestAnimationFrame(() => triggerRef.current?.focus());
  };

  // Settings has no provider-focus channel yet, so this lands on the Providers
  // tab; the action label names OpenCode so the next step is unambiguous.
  const openOpenCodeSignIn = useCallback(() => {
    setOpen(false);
    setQuery('');
    openProviderSettings();
  }, []);

  const switchToReplacement = useCallback(
    (issue: ModelProviderIssue) => {
      if (!issue.replacement) return;
      const provider = issue.replacementProvider ?? currentProviderId;
      const replacementRow =
        rows.find((row) => row.provider === provider && row.model.id === issue.replacement) ??
        rows.find((row) => row.model.id === issue.replacement);
      if (replacementRow) choose(replacementRow, false);
      else persist({ provider, model: issue.replacement });
      recordRecent(provider, issue.replacement);
      // The retired id must leave every cache, including the picker's own.
      invalidateProviderModelCatalog(provider);
      void load();
    },
    [rows, choose, persist, recordRecent, currentProviderId, load],
  );

  /** Next row in `delta` direction that can actually be chosen. */
  const stepEnabled = (from: number, delta: number): number => {
    if (flatRows.length === 0) return from;
    let index = from;
    for (let step = 0; step < flatRows.length; step += 1) {
      index = (index + delta + flatRows.length) % flatRows.length;
      if (!rowBlockReason(flatRows[index])) return index;
    }
    return from;
  };

  const onSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      if (flatRows.length === 0) return;
      const delta = event.key === 'ArrowDown' ? 1 : -1;
      setActive((current) => stepEnabled(current, delta));
      return;
    }
    if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      setActive(event.key === 'Home' ? 0 : Math.max(0, flatRows.length - 1));
      return;
    }
    if (event.key === 'Enter') {
      event.preventDefault();
      choose(flatRows[active]);
    }
  };

  // Tab stays inside the popover while it is open; focus is restored to the
  // trigger by `close()` and Radix's focus scope.
  const onContentKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'Tab' || event.defaultPrevented) return;
    const root = contentRef.current;
    if (!root) return;
    const nodes = Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((node) => node.tabIndex >= 0 && node.getAttribute('aria-hidden') !== 'true');
    if (nodes.length === 0) return;
    const first = nodes[0];
    const last = nodes[nodes.length - 1];
    const current = document.activeElement as HTMLElement | null;
    if (event.shiftKey) {
      if (!current || current === first || !root.contains(current)) {
        event.preventDefault();
        last.focus();
      }
    } else if (!current || current === last || !root.contains(current)) {
      event.preventDefault();
      first.focus();
    }
  };

  // Sheet host: Escape closes from anywhere inside (the search handler
  // stops propagation for its own Esc handling); Tab reuses the popover
  // focus trap so the sheet traps focus the same way.
  const onSheetKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    onContentKeyDown(event);
  };

  const activeModel = selectedRow?.model;
  const currentBlocked = blocked.find((row) => row.provider === currentProviderId);
  const modelName = currentBlocked
    ? 'Models unavailable'
    : activeModel?.name || profile?.aiModel || 'Select model';

  const activeDescendant =
    flatRows.length > 0 ? `${listId}-option-${active}` : undefined;

  const renderModelRow = (row: ModelRow, index: number) => {
    const isSelected =
      row.provider === currentProviderId && row.model.id === profile?.aiModel;
    const ctx = contextLabel(row.model.context);
    const pinned = favourites.has(favouriteKey(row));
    const name = row.model.name || row.model.id;
    const title = [
      name, name !== row.model.id && row.model.id, row.providerLabel,
      ctx && `${ctx} context`, row.alsoOn && alsoOnLabel(row.alsoOn),
    ].filter(Boolean).join(' · ');
    return (
      <div
        key={`${row.provider}:${row.model.id}`}
        className="haru-model-picker__row"
        data-active={index === active || undefined}
        onMouseMove={() => setActive(index)}
      >
        <button
          ref={index === active ? (node) => {
            activeRef.current = node;
          } : undefined}
          type="button"
          role="option"
          id={`${listId}-option-${index}`}
          title={title}
          tabIndex={-1}
          aria-selected={isSelected}
          data-active={index === active || undefined}
          onClick={() => choose(row)}
          className="haru-model-picker__option"
        >
          <span className="haru-model-picker__check">
            {isSelected && (
              <PhosphorIcon
                icon={CheckmarkCircle01Icon}
                size={17}
                filled
                strokeWidth={2}
                color="currentColor"
              />
            )}
          </span>
          <span className="haru-model-picker__model-name">{name}</span>
          {typeof row.model.free === 'boolean' && (
            <span className="haru-model-picker__context">{row.model.free ? 'free' : 'paid'}</span>
          )}
          {(providerFilter === null || query.trim() !== '') && <span className="haru-model-picker__provider-name">{row.providerLabel}</span>}
          {ctx && <span className="haru-model-picker__context">{ctx}</span>}
        </button>
        <button
          type="button"
          className="haru-model-picker__fav"
          data-pinned={pinned || undefined}
          tabIndex={index === active ? 0 : -1}
          aria-pressed={pinned}
          aria-label={`${pinned ? 'Unfavourite' : 'Favourite'} ${name}`}
          title={pinned ? 'Remove from favourites' : 'Add to favourites'}
          onClick={(event) => {
            event.stopPropagation();
            toggleFavouriteModel(favouriteKey(row));
            searchRef.current?.focus();
          }}
        >
          <PhosphorIcon
            icon={StarIcon}
            size={15}
            strokeWidth={1.6}
            filled={pinned}
            color={pinned ? 'var(--accent)' : 'var(--text-faint)'}
          />
        </button>
      </div>
    );
  };

  const pickerBody = (
    <div className="haru-model-picker__body">
        <label className="haru-model-picker__search">
          <PhosphorIcon icon={Search01Icon} size={15} strokeWidth={1.7} color="var(--text-faint)" />
          <input
            ref={searchRef}
            autoFocus
            role="combobox"
            aria-label="Search models and providers"
            aria-autocomplete="list"
            aria-expanded={open}
            aria-controls={listId}
            aria-activedescendant={activeDescendant}
            value={query}
            onChange={(event) => {
              setProviderFilter(null);
              setQuery(event.target.value);
            }}
            onKeyDown={onSearchKeyDown}
            placeholder="Search models or providers"
            spellCheck={false}
          />
          {loading && <span className="haru-model-picker__meta">loading</span>}
          {!loading && query.trim() !== '' && (
            <span className="haru-model-picker__meta mono">{usableRows.length}</span>
          )}
        </label>

        <div className="haru-model-picker__browser">
          <div className="haru-model-picker__providers" role="group" aria-label="Filter by provider">
            <button
              type="button"
              className="haru-model-picker__provider"
              aria-pressed={providerFilter === null}
              aria-label="All providers"
              onClick={() => browseProvider(null)}
            >
              <PhosphorIcon icon={SquaresFourIcon} size={14} filled={providerFilter === null} />
              <span>All</span>
              <span className="haru-model-picker__count">{railProviders.reduce((sum, [, count]) => sum + count, 0)}</span>
            </button>
            {railProviders.map(([provider, count]) => (
              <button
                key={provider}
                type="button"
                className="haru-model-picker__provider"
                aria-pressed={providerFilter === provider}
                aria-label={labelFor(provider)}
                title={labelFor(provider)}
                onClick={() => browseProvider(provider)}
              >
                <ProviderMark provider={provider} size={14} muted />
                <span>{labelFor(provider)}</span>
                <span className="haru-model-picker__count">{count}</span>
              </button>
            ))}
          </div>
          <div
            ref={listRef}
            id={listId}
            role="listbox"
            aria-label="Models by provider"
            className="haru-model-picker__list"
          >
            {[
              { label: 'Favourites', items: favouriteRows, offset: 0 },
              { label: 'Recent', items: recentRowsForFilter, offset: favouriteRows.length },
              { label: 'All models', items: restRows, offset: favouriteRows.length + recentRowsForFilter.length },
            ].map(({ label, items, offset }) => items.length > 0 && (
              <div key={label} className="haru-model-picker__group">
                <div className="haru-model-picker__group-label">{label}</div>
                {items.map((row, index) => renderModelRow(row, offset + index))}
              </div>
            ))}

            {!loading && flatRows.length === 0 && unsupportedRows.length === 0 && (
              <div className="haru-model-picker__empty">
                {blocked.length > 0
                  ? 'No usable models. A connected provider is unavailable below.'
                  : query.trim()
                    ? `No models match “${query.trim()}”.`
                    : providerFilter
                      ? `No models available from ${labelFor(providerFilter)}.`
                      : 'No models available. Connect a provider in Settings → Providers.'}
              </div>
            )}

            {!loading && flatRows.length === 0 && unsupportedRows.length > 0 && (
              <div className="haru-model-picker__empty">
                {blocked.length > 0
                  ? 'No usable models. A connected provider is unavailable below.'
                  : query.trim()
                    ? `No usable models match “${query.trim()}”.`
                    : 'No usable models available. The models below cannot run in Aleph yet.'}
              </div>
            )}

            {unsupportedRows.length > 0 && (
              <div
                className="haru-model-picker__group haru-model-picker__unsupported"
                data-testid="model-picker-unsupported"
              >
                <button
                  type="button"
                  className="haru-model-picker__unsupported-toggle"
                  aria-expanded={unsupportedOpen}
                  onClick={() => setUnsupportedOpen((value) => !value)}
                >
                  <PhosphorIcon
                    icon={ArrowDown01Icon}
                    size={12}
                    strokeWidth={1.8}
                    color="currentColor"
                    style={{
                      transform: unsupportedOpen ? 'rotate(180deg)' : 'none',
                      transition: 'transform 0.16s ease',
                      flexShrink: 0,
                    }}
                  />
                  <span>
                    {unsupportedRows.length}{' '}
                    {unsupportedRows.length === 1 ? 'model' : 'models'} not supported by this
                    harness
                  </span>
                </button>

                {unsupportedOpen &&
                  visibleUnsupportedGroups
                    .filter((group) => group.visibleRows.length > 0)
                    .map((group) => (
                      <div
                        key={group.key}
                        className="haru-model-picker__unsupported-subgroup"
                      >
                        <div className="haru-model-picker__unsupported-subgroup-head">
                          <span className="haru-model-picker__unsupported-route">
                            {group.label} ({group.rows.length})
                          </span>
                          <button
                            type="button"
                            className="haru-model-picker__manage"
                            onClick={(event) => {
                              event.stopPropagation();
                              void openUrl(OPENCODE_PROVIDER_DOCS_URL).catch(() => {});
                            }}
                          >
                            Docs
                            <PhosphorIcon
                              icon={ArrowSquareOut01Icon}
                              size={11}
                              strokeWidth={1.8}
                              color="currentColor"
                            />
                          </button>
                        </div>
                        <div
                          className="haru-model-picker__unsupported-reason-full"
                          title={group.reason}
                        >
                          {group.reason}
                        </div>
                        {group.visibleRows.map((row) => {
                          const name = row.model.name || row.model.id;
                          const unavailable = rowUnavailable(row);
                          return (
                            <div
                              key={`${row.provider}:${row.model.id}`}
                              role="option"
                              aria-selected={false}
                              aria-disabled="true"
                              title={`${name} · ${row.providerLabel} — ${unavailable?.reason ?? ''}`}
                              className="haru-model-picker__option haru-model-picker__option--disabled haru-model-picker__option--unsupported"
                            >
                              <span className="haru-model-picker__check" />
                              <span className="haru-model-picker__unsupported-main">
                                <span className="haru-model-picker__unsupported-title">
                                  <span className="haru-model-picker__model-name">{name}</span>
                                  <span className="haru-model-picker__unsupported-provider">
                                    {row.providerLabel}
                                  </span>
                                </span>
                                <span
                                  className="haru-model-picker__route-reason"
                                  title={unavailable?.reason}
                                >
                                  {unavailable?.group}
                                </span>
                              </span>
                            </div>
                          );
                        })}
                      </div>
                    ))}

                {unsupportedOpen && hiddenUnsupportedCount > 0 && (
                  <button
                    type="button"
                    className="haru-model-picker__unsupported-show-more"
                    onClick={() =>
                      setUnsupportedLimit((value) => value + UNSUPPORTED_PAGE_SIZE)
                    }
                  >
                    Show more ({hiddenUnsupportedCount} more)
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
        <div className="haru-model-picker__notices">
        {(modelIssues.length > 0 || freeSignInNeeded) && (
          <div className="haru-model-picker__blocked" data-testid="model-picker-notices">
            {freeSignInNeeded && (
              <div className="haru-model-picker__blocked-row">
                <ProviderMark provider={OPENCODE_ZEN_PROVIDER} size={14} muted />
                <div>
                  <div className="haru-model-picker__blocked-name">OpenCode</div>
                  <div className="haru-model-picker__blocked-detail">
                    {OPENCODE_FREE_MODELS_HINT}
                  </div>
                </div>
              </div>
            )}
            {modelIssues.map((issue) => {
              const href = issue.href;
              return (
                <div
                  key={`${issue.kind}:${issue.replacement ?? issue.text}`}
                  className="haru-model-picker__blocked-row"
                >
                  <div>
                    <div className="haru-model-picker__blocked-detail">{issue.text}</div>
                    {issue.replacement && (
                      <button
                        type="button"
                        className="haru-model-picker__manage"
                        onClick={() => switchToReplacement(issue)}
                      >
                        Switch to {issue.replacement}
                      </button>
                    )}
                    {href && (
                      <button
                        type="button"
                        className="haru-model-picker__manage"
                        onClick={() => void openUrl(href).catch(() => {})}
                      >
                        {issue.actionLabel ?? 'Open'}
                        <PhosphorIcon
                          icon={ArrowSquareOut01Icon}
                          size={11}
                          strokeWidth={1.8}
                          color="currentColor"
                        />
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
            {freeSignInNeeded && (
              <button
                type="button"
                className="haru-model-picker__manage"
                onClick={openOpenCodeSignIn}
              >
                Sign in to OpenCode
                <PhosphorIcon
                  icon={ArrowSquareOut01Icon}
                  size={11}
                  strokeWidth={1.8}
                  color="currentColor"
                />
              </button>
            )}
          </div>
        )}

        {blocked.length > 0 && (
          <div className="haru-model-picker__blocked">
            {blocked.map((row) => {
              const status = describeProviderStatus(row.provider, row);
              return (
                <div key={row.provider} className="haru-model-picker__blocked-row">
                  <ProviderMark provider={row.provider} size={14} muted />
                  <div>
                    <div className="haru-model-picker__blocked-name">
                      {row.name ?? labelFor(row.provider)}
                    </div>
                    <div className="haru-model-picker__blocked-detail">{status.label}</div>
                  </div>
                </div>
              );
            })}
            <button
              type="button"
              className="haru-model-picker__manage"
              onClick={() => {
                close(false);
                openProviderSettings();
              }}
            >
              Manage providers
              <PhosphorIcon icon={ArrowSquareOut01Icon} size={11} strokeWidth={1.8} color="currentColor" />
            </button>
          </div>
        )}
        </div>
        <div className="haru-model-picker__foot" data-testid="model-picker-sync">
          <div className="haru-model-picker__foot-row">
            <span
              className="haru-model-picker__meta"
              style={{ marginLeft: 'auto' }}
              aria-live="polite"
              title={
                lastSyncedAt
                  ? `Last synced ${new Date(lastSyncedAt).toLocaleString()}`
                  : 'No successful sync yet'
              }
            >
              {loading ? 'Syncing…' : lastSyncedAt ? `Synced ${syncClock(lastSyncedAt)}` : 'Not synced'}
            </span>
            <button
              type="button"
              className="haru-model-picker__manage"
              style={{ alignSelf: 'center', opacity: loading ? 0.6 : 1 }}
              disabled={loading}
              onClick={() => void load(true)}
            >
              <PhosphorIcon
                icon={RefreshIcon}
                size={11}
                strokeWidth={1.7}
                color="currentColor"
              />
              Refresh
            </button>
          </div>
        </div>
    </div>
  );

  const renderTrigger = (onClick?: () => void) => (
    <button
      ref={triggerRef}
      type="button"
      aria-label="Model and provider"
      aria-haspopup={narrow ? 'dialog' : 'listbox'}
      aria-expanded={open}
      title={`${labelFor(currentProviderId)} · ${modelName}`}
      className="haw-model-trigger haru-model-picker__trigger"
      data-open={open || undefined}
      onClick={onClick}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 6,
        height: compact ? 30 : 34,
        padding: '0 7px',
        maxWidth: compact ? 250 : 330,
        minWidth: 0,
        borderRadius: 'var(--radius-input)',
        border: 'none',
        background: 'transparent',
        color: 'var(--text-main)',
        cursor: 'pointer',
        fontSize: compact ? 'var(--font-2xs)' : 'var(--font-xs)',
        fontFamily: FONTS.sans,
      }}
    >
      <ProviderMark provider={currentProviderId} size={compact ? 12 : 14} muted />
      <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
        {modelName}
      </span>
      <PhosphorIcon
        icon={ArrowDown01Icon}
        size={12}
        strokeWidth={1.8}
        color="var(--text-faint)"
        style={{ transform: open ? 'rotate(180deg)' : 'none', transition: 'transform 0.16s ease', flexShrink: 0 }}
      />
    </button>
  );

  return (
    <div ref={rootRef} style={{ position: 'relative', display: 'inline-flex', minWidth: 0 }}>
      {narrow ? (
        renderTrigger(() => setOpen((value) => !value))
      ) : (
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger asChild>{renderTrigger()}</PopoverTrigger>

          <PopoverContent
            ref={contentRef}
            side="top"
            align="start"
            sideOffset={8}
            collisionPadding={12}
            className="haru-model-picker-popover"
            style={{ width: 'min(500px, calc(100vw - 24px))', padding: 0 }}
            aria-label="Choose a model"
            onKeyDown={onContentKeyDown}
            onOpenAutoFocus={(event) => {
              event.preventDefault();
              window.requestAnimationFrame(() => searchRef.current?.focus());
            }}
            onEscapeKeyDown={(event) => event.stopPropagation()}
          >
            {pickerBody}
          </PopoverContent>
        </Popover>
      )}

      <AnimatePresence>
        {narrow && open && (
          <div
            className="haru-model-picker-sheet-backdrop"
            data-testid="model-picker-sheet-backdrop"
            onClick={() => close()}
          >
            <motion.div
              ref={contentRef}
              className="haru-model-picker-sheet"
              role="dialog"
              aria-modal="true"
              aria-label="Choose a model"
              data-testid="model-picker-sheet"
              initial={reduceMotion ? { opacity: 0 } : { y: '100%' }}
              animate={reduceMotion ? { opacity: 1 } : { y: 0 }}
              exit={reduceMotion ? { opacity: 0 } : { y: '100%' }}
              transition={smooth}
              drag={reduceMotion ? false : 'y'}
              dragListener={false}
              dragControls={sheetDragControls}
              dragConstraints={{ top: 0, bottom: 0 }}
              dragElastic={{ top: 0, bottom: 0.5 }}
              onDragEnd={(_, info) => {
                if (info.offset.y > 72 || info.velocity.y > 400) close();
              }}
              onKeyDown={onSheetKeyDown}
              onClick={(event) => event.stopPropagation()}
            >
              <div
                className="haru-model-picker-sheet__grabber-zone"
                onPointerDown={(event) => {
                  if (!reduceMotion) sheetDragControls.start(event);
                }}
              >
                <button
                  type="button"
                  className="haru-model-picker-sheet__grabber"
                  aria-label="Close model picker"
                  onClick={() => close()}
                >
                  <span aria-hidden />
                </button>
              </div>
              {pickerBody}
            </motion.div>
          </div>
        )}
      </AnimatePresence>
    </div>
  );
}
