import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  ArrowClockwiseIcon,
  ArrowSquareOutIcon,
  CaretDownIcon,
  CheckIcon,
  MagnifyingGlassIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { ProviderMark } from '../../components/settings/ProviderMark';
import { describeProviderStatus } from '../../components/settings/providerStatus';
import { requestSettingsTab } from '../../components/settings/settingsNav';
import {
  dedupeOpenCodeModels,
  describeModelProviderError,
  filterModelsForProvider,
  providerIsUsable,
  providerList,
  providerListModels,
  unsupportedModelReason,
  type ModelProviderIssue,
  type ProviderInfo,
  type ProviderModelListResponse,
} from '../../lib/api/providers';
import { useAgentWindowStore } from '../agentStore';
import './bots.css';

const RECENT_KEY = 'haru:crew-model-recent';
const RECENT_LIMIT = 5;
const SUGGESTED_PER_PROVIDER = 4;
const POPOVER_WIDTH = 328;

const PROVIDER_LABELS: Record<string, string> = {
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

type CrewModel = ProviderModelListResponse['models'][number];

interface CrewModelRow {
  provider: string;
  providerLabel: string;
  model: CrewModel;
  alsoOn?: string;
  unsupported?: string;
}

interface PopoverPlacement {
  left: number;
  width: number;
  top?: number;
  bottom?: number;
  maxHeight: number;
}

export interface CrewModelSelection {
  provider: string | null;
  model: string | null;
  effort: string | null;
  variant: string | null;
}

export interface CrewModelPickerProps {
  provider: string | null;
  model: string | null;
  effort?: string | null;
  variant?: string | null;
  disabled?: boolean;
  label?: string;
  allowDefault?: boolean;
  defaultLabel?: string;
  defaultHint?: string;
  onSelect: (selection: CrewModelSelection) => void;
}

function providerLabelFor(provider: string, info?: ProviderInfo): string {
  return info?.name?.trim() || PROVIDER_LABELS[provider] || provider;
}

function rowKey(provider: string, model: string): string {
  return `${provider}::${model}`.toLowerCase();
}

function contextLabel(context: number | undefined): string | null {
  if (!context) return null;
  if (context >= 1_000_000) return `${Math.round(context / 100_000) / 10}M`;
  if (context >= 1_000) return `${Math.round(context / 1000)}K`;
  return String(context);
}

function priceLabel(model: CrewModel): string | null {
  if (model.free === true) return 'free';
  if (model.free === false) return 'paid';
  return null;
}

function readRecent(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((value): value is string => typeof value === 'string' && value.trim().length > 0)
      .slice(0, RECENT_LIMIT);
  } catch {
    return [];
  }
}

function writeRecent(keys: string[]): void {
  try {
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(keys));
  } catch {
    // Storage unavailable (private mode, quota): recency stays in memory.
  }
}

function syncClock(ts: number): string {
  const date = new Date(ts);
  return `${String(date.getHours()).padStart(2, '0')}:${String(date.getMinutes()).padStart(2, '0')}`;
}

function openProviderSettings(): void {
  requestSettingsTab('providers');
  useAgentWindowStore.getState().setSettingsOpen(true);
  window.dispatchEvent(new CustomEvent('haru:open-settings'));
}

function alsoOnLabel(provider: string): string {
  if (provider === 'opencode') return 'also on Zen';
  if (provider === 'opencode-go') return 'also on Go';
  return `also on ${PROVIDER_LABELS[provider] ?? provider}`;
}

function sameIssue(a: ModelProviderIssue, b: ModelProviderIssue): boolean {
  return a.kind === b.kind && a.text === b.text && a.replacement === b.replacement;
}

function modelMatches(row: CrewModelRow, needle: string): boolean {
  if (!needle) return true;
  return [row.model.name ?? '', row.model.id, row.providerLabel, row.provider]
    .join(' ')
    .toLowerCase()
    .includes(needle);
}

/**
 * Crew bot model picker.
 *
 * This is deliberately separate from the coding-harness ModelPicker: a Crew
 * member pins its own provider + model (or inherits the default), so this
 * picker reads the provider catalog for the bot, remembers the bot's own recent
 * picks, and writes provider/model straight to the bot profile.
 */
export default function CrewModelPicker({
  provider,
  model,
  effort = null,
  variant = null,
  disabled = false,
  label = 'Model',
  allowDefault = true,
  defaultLabel = 'Default model',
  defaultHint = 'Uses your default model from Settings',
  onSelect,
}: CrewModelPickerProps) {
  const [open, setOpen] = useState(false);
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [rows, setRows] = useState<CrewModelRow[]>([]);
  const [blocked, setBlocked] = useState<ProviderInfo[]>([]);
  const [issues, setIssues] = useState<ModelProviderIssue[]>([]);
  const [loading, setLoading] = useState(false);
  const [lastSyncedAt, setLastSyncedAt] = useState(0);
  const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const [unsupportedOpen, setUnsupportedOpen] = useState(false);
  const [recent, setRecent] = useState<string[]>(readRecent);
  const [placement, setPlacement] = useState<PopoverPlacement | null>(null);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const providerRef = useRef(provider);
  providerRef.current = provider;
  const loadSeq = useRef(0);

  const close = useCallback((restoreFocus = true) => {
    setOpen(false);
    setQuery('');
    setExpanded(new Set());
    setUnsupportedOpen(false);
    if (restoreFocus) {
      window.requestAnimationFrame(() => triggerRef.current?.focus({ preventScroll: true }));
    }
  }, []);

  const load = useCallback(async (force = false) => {
    const seq = ++loadSeq.current;
    setLoading(true);
    try {
      const stored = await providerList();
      if (seq !== loadSeq.current) return;
      const offered = Array.isArray(stored) ? stored : [];
      setProviders(offered);
      const usable = offered.filter(providerIsUsable);
      const blockedRows = offered.filter((row) => row.has_key && !providerIsUsable(row));
      const currentProvider = providerRef.current;
      const targets = [...usable];
      if (
        currentProvider &&
        !targets.some((row) => row.provider === currentProvider)
      ) {
        const existing = offered.find((row) => row.provider === currentProvider);
        targets.push(
          existing ?? {
            provider: currentProvider,
            has_key: false,
            base_url: null,
            model: null,
          },
        );
      }
      const priority = (id: string) =>
        id === 'opencode-go' ? 0 : id === 'opencode' ? 1 : 2;
      targets.sort(
        (a, b) =>
          priority(a.provider) - priority(b.provider) ||
          providerLabelFor(a.provider, a).localeCompare(providerLabelFor(b.provider, b)),
      );

      const settled = await Promise.allSettled(
        targets.map(async (info) => ({
          info,
          response: await providerListModels(info.provider, { force }),
        })),
      );
      if (seq !== loadSeq.current) return;

      const nextRows: CrewModelRow[] = [];
      const nextIssues: ModelProviderIssue[] = [];
      const entitlementProviders = new Set<string>();
      let lastSync = 0;
      let syncComplete = settled.length > 0;

      for (const result of settled) {
        if (result.status !== 'fulfilled') {
          syncComplete = false;
          continue;
        }
        const { info, response } = result.value;
        const source = response?.source;
        const listed =
          source === 'unavailable' || source === 'error'
            ? []
            : response?.models ?? [];
        const issue = describeModelProviderError(info.provider, response?.error);
        const models =
          issue?.kind === 'go-entitlement'
            ? []
            : filterModelsForProvider(info.provider, listed);
        if (issue?.kind === 'go-entitlement') entitlementProviders.add(info.provider);
        for (const candidate of models) {
          const reason = unsupportedModelReason(candidate);
          nextRows.push({
            provider: info.provider,
            providerLabel: providerLabelFor(info.provider, info),
            model: candidate,
            ...(reason ? { unsupported: reason } : {}),
          });
        }
        if (issue && !nextIssues.some((seen) => sameIssue(seen, issue))) {
          nextIssues.push(issue);
        }
        const fresh =
          Boolean(response) &&
          source !== 'error' &&
          source !== 'unavailable' &&
          !response?.error &&
          issue?.kind !== 'go-entitlement';
        if (fresh) lastSync = Math.max(lastSync, Date.now());
        else syncComplete = false;
      }

      const blockedNow = [...blockedRows];
      for (const providerId of entitlementProviders) {
        if (blockedNow.some((row) => row.provider === providerId)) continue;
        blockedNow.push({
          provider: providerId,
          has_key: true,
          base_url: null,
          model: null,
          availability: 'models_unavailable',
          availability_reason: 'plan_upgrade_required',
        });
      }

      const deduped = dedupeOpenCodeModels(nextRows, offered) as CrewModelRow[];
      setBlocked(blockedNow);
      setRows(deduped);
      setIssues(nextIssues);
      if (syncComplete && lastSync > 0) {
        setLastSyncedAt((current) => Math.max(current, lastSync));
      }
    } catch {
      if (seq !== loadSeq.current) return;
      setBlocked([]);
      setRows([]);
      setIssues([]);
    } finally {
      if (seq === loadSeq.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setExpanded(new Set());
    setUnsupportedOpen(false);
    const frame = window.requestAnimationFrame(() => {
      searchRef.current?.focus({ preventScroll: true });
    });
    void load();
    return () => window.cancelAnimationFrame(frame);
  }, [open, load]);

  useEffect(() => {
    if (!open) return;
    const handler = () => {
      void load(true);
    };
    window.addEventListener('haru:provider-models-invalidated', handler);
    return () => window.removeEventListener('haru:provider-models-invalidated', handler);
  }, [open, load]);

  useLayoutEffect(() => {
    if (!open) {
      setPlacement(null);
      return;
    }
    const place = (event?: Event) => {
      if (
        event?.type === 'scroll' &&
        event.target instanceof Node &&
        menuRef.current?.contains(event.target)
      ) {
        return;
      }
      const anchor = triggerRef.current?.getBoundingClientRect();
      if (!anchor) return;
      const width = Math.min(POPOVER_WIDTH, window.innerWidth - 16);
      const left = Math.max(8, Math.min(anchor.right - width, window.innerWidth - width - 8));
      const spaceBelow = window.innerHeight - anchor.bottom - 8;
      const spaceAbove = anchor.top - 8;
      if (spaceBelow >= 260 || spaceBelow >= spaceAbove) {
        setPlacement({
          left,
          width,
          top: anchor.bottom + 6,
          maxHeight: Math.min(430, Math.max(180, spaceBelow)),
        });
      } else {
        setPlacement({
          left,
          width,
          bottom: window.innerHeight - anchor.top + 6,
          maxHeight: Math.min(430, Math.max(180, spaceAbove)),
        });
      }
    };
    place();
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    return () => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (rootRef.current?.contains(target) || menuRef.current?.contains(target)) return;
      close(false);
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    return () => document.removeEventListener('pointerdown', onPointerDown, true);
  }, [open, close]);

  const providerInfo = useCallback(
    (id: string) => providers.find((row) => row.provider === id),
    [providers],
  );

  const currentRow = useMemo(() => {
    if (!provider || !model) return undefined;
    const key = rowKey(provider, model);
    return rows.find((row) => rowKey(row.provider, row.model.id) === key);
  }, [model, provider, rows]);

  const currentProviderInfo = provider ? providerInfo(provider) : undefined;
  const currentProviderLabel = provider ? providerLabelFor(provider, currentProviderInfo) : '';
  const currentName =
    !provider && !model
      ? defaultLabel
      : provider && !model
        ? 'Provider default'
        : currentRow?.model.name || model || '';
  const currentWarning = useMemo(() => {
    if (!provider) return undefined;
    if (currentProviderInfo && !providerIsUsable(currentProviderInfo)) {
      return describeProviderStatus(provider, currentProviderInfo).label;
    }
    if (currentRow?.unsupported) return currentRow.unsupported;
    return undefined;
  }, [currentProviderInfo, currentRow?.unsupported, provider]);

  const choose = useCallback(
    (
      nextProvider: string | null,
      nextModel: string | null,
      row?: CrewModelRow,
      nextEffort: string | null = null,
      nextVariant: string | null = null,
    ) => {
      if (row) {
        const key = rowKey(row.provider, row.model.id);
        setRecent((previous) => {
          const next = [key, ...previous.filter((entry) => entry !== key)].slice(
            0,
            RECENT_LIMIT,
          );
          writeRecent(next);
          return next;
        });
      }
      onSelect({
        provider: nextProvider,
        model: nextModel,
        effort: nextEffort,
        variant: nextVariant,
      });
      close(true);
    },
    [close, onSelect],
  );

  const chooseEffort = useCallback(
    (nextEffort: string | null) => {
      if (!provider || !model) return;
      onSelect({ provider, model, effort: nextEffort, variant: variant ?? null });
      close(true);
    },
    [close, model, onSelect, provider, variant],
  );

  const needle = query.trim().toLowerCase();
  const availableRows = useMemo(() => rows.filter((row) => !row.unsupported), [rows]);
  const unsupportedRows = useMemo(() => rows.filter((row) => Boolean(row.unsupported)), [rows]);
  const currentKey = provider && model ? rowKey(provider, model) : null;
  const recentRows = useMemo(() => {
    const resolved: CrewModelRow[] = [];
    for (const key of recent) {
      if (key === currentKey) continue;
      const row = availableRows.find(
        (candidate) => rowKey(candidate.provider, candidate.model.id) === key,
      );
      if (row && !resolved.some((seen) => rowKey(seen.provider, seen.model.id) === key)) {
        resolved.push(row);
      }
    }
    return resolved;
  }, [availableRows, currentKey, recent]);
  const recentKeys = useMemo(
    () => new Set(recentRows.map((row) => rowKey(row.provider, row.model.id))),
    [recentRows],
  );

  const filteredAvailable = useMemo(
    () => availableRows.filter((row) => modelMatches(row, needle)),
    [availableRows, needle],
  );
  const filteredUnsupported = useMemo(
    () => unsupportedRows.filter((row) => modelMatches(row, needle)),
    [needle, unsupportedRows],
  );

  const groups = useMemo(() => {
    const byProvider = new Map<string, CrewModelRow[]>();
    for (const row of filteredAvailable) {
      if (currentKey && rowKey(row.provider, row.model.id) === currentKey) continue;
      if (recentKeys.has(rowKey(row.provider, row.model.id))) continue;
      const list = byProvider.get(row.provider) ?? [];
      list.push(row);
      byProvider.set(row.provider, list);
    }
    const priority = (id: string) =>
      id === 'opencode-go' ? 0 : id === 'opencode' ? 1 : 2;
    return [...byProvider.entries()]
      .sort(([a], [b]) => {
        const pa = providerInfo(a);
        const pb = providerInfo(b);
        return (
          priority(a) - priority(b) ||
          providerLabelFor(a, pa).localeCompare(providerLabelFor(b, pb))
        );
      })
      .map(([providerId, list]) => {
        const info = providerInfo(providerId);
        const openGroup = expanded.has(providerId) || Boolean(needle);
        const visible = openGroup ? list : list.slice(0, SUGGESTED_PER_PROVIDER);
        return {
          provider: providerId,
          providerLabel: providerLabelFor(providerId, info),
          info,
          rows: visible,
          total: list.length,
          expanded: openGroup,
          canToggle: !needle && list.length > SUGGESTED_PER_PROVIDER,
        };
      });
  }, [currentKey, expanded, filteredAvailable, needle, providerInfo, recentKeys]);

  const toggleGroup = (providerId: string) => {
    setExpanded((previous) => {
      const next = new Set(previous);
      if (next.has(providerId)) next.delete(providerId);
      else next.add(providerId);
      return next;
    });
  };

  const renderRow = (row: CrewModelRow, opts?: { showProvider?: boolean }) => {
    const selected = currentKey === rowKey(row.provider, row.model.id);
    const name = row.model.name || row.model.id;
    const ctx = contextLabel(row.model.context);
    const price = priceLabel(row.model);
    const meta = [
      opts?.showProvider ? row.providerLabel : null,
      row.alsoOn ? alsoOnLabel(row.alsoOn) : null,
      price,
      ctx ? `${ctx} context` : null,
    ].filter(Boolean);
    return (
      <button
        key={`${row.provider}:${row.model.id}`}
        type="button"
        role="option"
        data-crew-model-option=""
        aria-selected={selected}
        aria-label={`${name}${opts?.showProvider ? ` · ${row.providerLabel}` : ''}`}
        title={[name, name !== row.model.id ? row.model.id : null, row.providerLabel, ...meta]
          .filter(Boolean)
          .join(' · ')}
        tabIndex={-1}
        className="haw-crew-model-option"
        data-selected={selected || undefined}
        onClick={() => {
          const levels = row.model.thinking_levels ?? [];
          const nextEffort =
            row.model.supports_thinking && effort && levels.includes(effort) ? effort : null;
          choose(row.provider, row.model.id, row, nextEffort, null);
        }}
      >
        <span className="haw-crew-model-option-check" aria-hidden="true">
          {selected && (
            <PhosphorIcon icon={CheckIcon} size={14} strokeWidth={2} color="currentColor" />
          )}
        </span>
        <span className="haw-crew-model-option-copy">
          <span className="haw-crew-model-option-name">{name}</span>
          {meta.length > 0 && (
            <span className="haw-crew-model-option-meta">{meta.join(' · ')}</span>
          )}
        </span>
      </button>
    );
  };

  const moveActive = (delta: number) => {
    const menu = menuRef.current;
    if (!menu) return;
    const options = Array.from(
      menu.querySelectorAll<HTMLButtonElement>('[data-crew-model-option]:not(:disabled)'),
    );
    if (options.length === 0) return;
    const current = options.indexOf(document.activeElement as HTMLButtonElement);
    const next =
      current < 0
        ? delta > 0
          ? 0
          : options.length - 1
        : (current + delta + options.length) % options.length;
    options[next]?.focus({ preventScroll: true });
    options[next]?.scrollIntoView?.({ block: 'nearest' });
  };

  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      if (event.target instanceof HTMLInputElement && event.target.value.trim()) return;
      event.preventDefault();
      moveActive(event.key === 'ArrowDown' ? 1 : -1);
    }
  };

  const switchToReplacement = (issue: ModelProviderIssue) => {
    if (!issue.replacement) return;
    const replacementProvider = issue.replacementProvider ?? provider;
    const row = rows.find(
      (candidate) =>
        candidate.model.id === issue.replacement &&
        (!replacementProvider || candidate.provider === replacementProvider),
    );
    if (row) choose(row.provider, row.model.id, row);
    else choose(replacementProvider ?? null, issue.replacement);
  };

  const thinkingLevels = useMemo(
    () =>
      provider && model && currentRow?.model.supports_thinking
        ? currentRow.model.thinking_levels ?? []
        : [],
    [currentRow?.model.supports_thinking, currentRow?.model.thinking_levels, model, provider],
  );

  const empty =
    !loading && availableRows.length === 0 && unsupportedRows.length === 0;
  const noMatches =
    !loading &&
    Boolean(needle) &&
    filteredAvailable.length === 0 &&
    filteredUnsupported.length === 0;

  const menu =
    open && placement
      ? createPortal(
          <div
            ref={menuRef}
            id="crew-model-picker-menu"
            role="dialog"
            aria-label="Choose a model"
            aria-modal="false"
            className="haw-crew-model-popover"
            style={{
              left: placement.left,
              top: placement.top,
              bottom: placement.bottom,
              width: placement.width,
              maxHeight: placement.maxHeight,
            }}
            onKeyDown={onMenuKeyDown}
          >
            <div className="haw-crew-model-search">
              <PhosphorIcon
                icon={MagnifyingGlassIcon}
                size={14}
                strokeWidth={1.8}
                color="currentColor"
              />
              <input
                ref={searchRef}
                type="search"
                aria-label="Search models"
                placeholder="Search models or providers"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Escape') {
                    event.preventDefault();
                    event.stopPropagation();
                    close(true);
                  } else if (event.key === 'ArrowDown') {
                    event.preventDefault();
                    moveActive(1);
                  } else if (event.key === 'ArrowUp') {
                    event.preventDefault();
                    moveActive(-1);
                  }
                }}
                spellCheck={false}
              />
              {query && (
                <button
                  type="button"
                  className="haw-crew-model-clear"
                  aria-label="Clear model search"
                  onClick={() => setQuery('')}
                >
                  <PhosphorIcon icon={XIcon} size={12} strokeWidth={2} color="currentColor" />
                </button>
              )}
            </div>

            <div
              className="haw-crew-model-scroll"
              role="listbox"
              aria-label="Crew models"
            >
              {!needle && (
                <>
                  {allowDefault && (
                    <button
                      type="button"
                      role="option"
                      data-crew-model-option=""
                      aria-selected={!provider}
                      aria-label={defaultLabel}
                      tabIndex={-1}
                      className="haw-crew-model-option"
                      data-selected={!provider || undefined}
                      onClick={() => choose(null, null)}
                    >
                      <span className="haw-crew-model-option-check" aria-hidden="true">
                        {!provider && (
                          <PhosphorIcon
                            icon={CheckIcon}
                            size={14}
                            strokeWidth={2}
                            color="currentColor"
                          />
                        )}
                      </span>
                      <span className="haw-crew-model-option-copy">
                        <span className="haw-crew-model-option-name">{defaultLabel}</span>
                        <span className="haw-crew-model-option-meta">{defaultHint}</span>
                      </span>
                    </button>
                  )}

                  {provider && (
                    <button
                      type="button"
                      role="option"
                      data-crew-model-option=""
                      aria-selected
                      aria-label={`Current model: ${currentName}`}
                      tabIndex={-1}
                      className="haw-crew-model-option"
                      data-selected
                      onClick={() => close(true)}
                    >
                      <span className="haw-crew-model-option-check" aria-hidden="true">
                        <PhosphorIcon
                          icon={CheckIcon}
                          size={14}
                          strokeWidth={2}
                          color="currentColor"
                        />
                      </span>
                      <span className="haw-crew-model-current-mark" aria-hidden="true">
                        <ProviderMark provider={provider} size={14} muted />
                      </span>
                      <span className="haw-crew-model-option-copy">
                        <span className="haw-crew-model-option-name">{currentName}</span>
                        <span
                          className="haw-crew-model-option-meta"
                          data-warning={currentWarning ? 'true' : undefined}
                        >
                          {currentWarning
                            ? `${currentProviderLabel} · ${currentWarning}`
                            : currentProviderLabel}
                        </span>
                      </span>
                    </button>
                  )}
                </>
              )}

              {recentRows.length > 0 && !needle && (
                <div className="haw-crew-model-group">
                  <div className="haw-crew-model-group-label">Recent</div>
                  {recentRows
                    .filter((row) => modelMatches(row, needle))
                    .map((row) => renderRow(row, { showProvider: true }))}
                </div>
              )}

              {groups.map((group) => (
                <div
                  key={group.provider}
                  className="haw-crew-model-group"
                  role="group"
                  aria-label={group.providerLabel}
                >
                  <div className="haw-crew-model-group-label">
                    <ProviderMark provider={group.provider} size={13} muted />
                    <span className="haw-crew-model-group-name">{group.providerLabel}</span>
                    <span className="haw-crew-model-group-count">{group.total}</span>
                  </div>
                  {group.rows.map((row) => renderRow(row))}
                  {group.canToggle && (
                    <button
                      type="button"
                      className="haw-crew-model-more"
                      aria-expanded={group.expanded}
                      onClick={() => toggleGroup(group.provider)}
                    >
                      {group.expanded
                        ? 'Show suggested'
                        : `Show all (${group.total})`}
                    </button>
                  )}
                </div>
              ))}

              {loading && rows.length === 0 && (
                <p className="haw-crew-model-state" role="status">
                  Loading models…
                </p>
              )}

              {empty && (
                <p className="haw-crew-model-state">
                  No models available. Connect a provider in Settings → Providers.
                </p>
              )}

              {noMatches && (
                <p className="haw-crew-model-state">
                  No models match “{query.trim()}”.
                </p>
              )}

              {filteredUnsupported.length > 0 && (
                <div className="haw-crew-model-unsupported">
                  <button
                    type="button"
                    className="haw-crew-model-more"
                    aria-expanded={unsupportedOpen || Boolean(needle)}
                    onClick={() => setUnsupportedOpen((value) => !value)}
                  >
                    {filteredUnsupported.length}{' '}
                    {filteredUnsupported.length === 1 ? 'model' : 'models'} not
                    supported by Aleph
                  </button>
                  {(unsupportedOpen || Boolean(needle)) &&
                    filteredUnsupported.map((row) => (
                      <div
                        key={`${row.provider}:${row.model.id}`}
                        className="haw-crew-model-unsupported-row"
                        title={row.unsupported}
                      >
                        <span className="haw-crew-model-option-name">
                          {row.model.name || row.model.id}
                        </span>
                        <span className="haw-crew-model-option-meta">
                          {row.providerLabel} · {row.unsupported}
                        </span>
                      </div>
                    ))}
                </div>
              )}

              {issues.length > 0 && (
                <div className="haw-crew-model-notices">
                  {issues.map((issue) => (
                    <div
                      key={`${issue.kind}:${issue.replacement ?? issue.text}`}
                      className="haw-crew-model-notice"
                    >
                      <PhosphorIcon
                        icon={WarningCircleIcon}
                        size={13}
                        strokeWidth={1.8}
                        color="currentColor"
                      />
                      <div className="haw-crew-model-notice-copy">
                        <span>{issue.text}</span>
                        {issue.replacement && (
                          <button
                            type="button"
                            className="haw-crew-model-link"
                            onClick={() => switchToReplacement(issue)}
                          >
                            Switch to {issue.replacement}
                          </button>
                        )}
                        {issue.href && (
                          <button
                            type="button"
                            className="haw-crew-model-link"
                            onClick={() => {
                              void openUrl(issue.href ?? '').catch(() => {});
                            }}
                          >
                            {issue.actionLabel ?? 'Open'}
                            <PhosphorIcon
                              icon={ArrowSquareOutIcon}
                              size={11}
                              strokeWidth={1.8}
                              color="currentColor"
                            />
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}

              {blocked.length > 0 && (
                <div className="haw-crew-model-blocked">
                  <div className="haw-crew-model-group-label">Unavailable</div>
                  {blocked.map((row) => (
                    <div key={row.provider} className="haw-crew-model-blocked-row">
                      <ProviderMark provider={row.provider} size={14} muted />
                      <div className="haw-crew-model-blocked-copy">
                        <span>{row.name || providerLabelFor(row.provider, row)}</span>
                        <small>{describeProviderStatus(row.provider, row).label}</small>
                      </div>
                    </div>
                  ))}
                  <button
                    type="button"
                    className="haw-crew-model-link"
                    onClick={() => {
                      close(false);
                      openProviderSettings();
                    }}
                  >
                    Manage providers
                    <PhosphorIcon
                      icon={ArrowSquareOutIcon}
                      size={11}
                      strokeWidth={1.8}
                      color="currentColor"
                    />
                  </button>
                </div>
              )}
            </div>

            {thinkingLevels.length > 0 && (
              <div className="haw-crew-model-thinking">
                <span className="haw-crew-model-thinking-label">Thinking</span>
                <div
                  className="haw-crew-model-thinking-pills"
                  role="group"
                  aria-label="Thinking level"
                >
                  <button
                    type="button"
                    className="haw-crew-model-thinking-pill"
                    aria-pressed={!effort}
                    onClick={() => chooseEffort(null)}
                  >
                    Default
                  </button>
                  {thinkingLevels.map((level) => (
                    <button
                      key={level}
                      type="button"
                      className="haw-crew-model-thinking-pill"
                      aria-pressed={effort === level}
                      onClick={() => chooseEffort(level)}
                    >
                      {level}
                    </button>
                  ))}
                </div>
              </div>
            )}

            <div className="haw-crew-model-foot">
              <span className="haw-crew-model-sync" aria-live="polite">
                {loading
                  ? 'Syncing…'
                  : lastSyncedAt
                    ? `Synced ${syncClock(lastSyncedAt)}`
                    : 'Not synced'}
              </span>
              <button
                type="button"
                className="haw-crew-model-refresh"
                disabled={loading}
                onClick={() => void load(true)}
              >
                <PhosphorIcon
                  icon={ArrowClockwiseIcon}
                  size={12}
                  strokeWidth={1.8}
                  color="currentColor"
                />
                Refresh
              </button>
            </div>
          </div>,
          document.body,
        )
      : null;

  return (
    <div className="haw-crew-model" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="haw-crew-model-trigger"
        aria-label={label === 'Model' ? 'Crew model' : label}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? 'crew-model-picker-menu' : undefined}
        title={
          provider
            ? `${currentProviderLabel} · ${currentName}${currentWarning ? ` · ${currentWarning}` : ''}`
            : 'Default model'
        }
        disabled={disabled}
        onClick={() => (open ? close(false) : setOpen(true))}
      >
        <span className="haw-crew-model-trigger-label">{label}</span>
        <span className="haw-crew-model-trigger-value">
          {provider ? (
            <ProviderMark provider={provider} size={14} muted />
          ) : (
            <span className="haw-crew-model-default-dot" aria-hidden="true" />
          )}
          <span className="haw-crew-model-trigger-name">{currentName}</span>
          {currentWarning && (
            <span className="haw-crew-model-warning-dot" aria-hidden="true" />
          )}
          <PhosphorIcon
            icon={CaretDownIcon}
            size={12}
            strokeWidth={1.8}
            color="currentColor"
          />
        </span>
      </button>
      {menu}
    </div>
  );
}
