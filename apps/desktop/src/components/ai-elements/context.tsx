import { useEffect, useState, useSyncExternalStore } from 'react';
import { Popover, PopoverContent, PopoverTrigger } from '../../packages/ui/primitives/popover';
import { harnessContextReport } from '../../lib/api/harness';
import { readModelWindow, subscribeToModelWindows } from '../../lib/api/providers';
import { MODEL_CATALOG } from '../../lib/models';
import { useStore } from '../../store';

export interface ContextSectionSnapshot {
  id: string;
  label: string;
  chars: number;
  tokens_est: number;
}

export interface ContextMessageSnapshot {
  index: number;
  role: string;
  chars: number;
  tokens_est: number;
  preview: string;
}

export interface ContextSnapshot {
  turn?: number;
  session_id?: string;
  model?: string | null;
  provider?: string | null;
  context_window?: number;
  context_window_estimated?: boolean;
  usage_basis?: string;
  last_prompt_tokens?: number;
  last_completion_tokens?: number;
  last_total_tokens?: number;
  last_cached_tokens?: number;
  estimated_context_tokens?: number;
  system_prompt_chars?: number;
  sections?: ContextSectionSnapshot[];
  loaded_tools?: {
    total?: number;
    deferred_loaded?: string[];
    names?: string[];
  };
  history_count?: number;
  messages?: ContextMessageSnapshot[];
  attachments?: Array<{ path: string; media_type: string }>;
}

type TabId = 'overview' | 'tools' | 'history';

const SECTION_COLORS: Record<string, string> = {
  system_base: 'var(--accent)',
  skills: 'var(--info)',
  constraints: 'var(--warning)',
  continuity: 'var(--success)',
  workspace: 'color-mix(in srgb, var(--accent) 68%, var(--info))',
  tools: 'color-mix(in srgb, var(--accent) 42%, var(--text-dim))',
  history: 'color-mix(in srgb, var(--text-main) 45%, var(--accent))',
  notices: 'color-mix(in srgb, var(--warning) 65%, transparent)',
};

export function ContextUsage({
  used,
  output,
  total,
  modelId,
  runProvider,
  dir,
  threadId,
  sessionId,
  snapshot,
}: {
  used?: number;
  output?: number;
  total?: number;
  modelId?: string | null;
  runProvider?: string | null;
  dir?: string;
  threadId?: string;
  sessionId?: string;
  snapshot?: ContextSnapshot | null;
}) {
  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<TabId>('overview');
  const [fetched, setFetched] = useState<{ scope: string; data: ContextSnapshot } | null>(null);
  const selectedModel = useStore((store) => store.profile?.aiModel);
  const selectedProvider = useStore((store) => store.profile?.aiEditApiProvider);
  // The selected provider is part of the fetch identity: a provider-only
  // switch must not reuse a report fetched for the previous provider.
  const scope = JSON.stringify([dir, threadId, sessionId, selectedProvider ?? null]);
  const liveSnapshot = snapshot && (!sessionId || snapshot.session_id === sessionId) ? snapshot : null;
  const report = liveSnapshot ?? (fetched?.scope === scope ? fetched.data : undefined);
  const actualModel = report?.model ?? modelId;
  const actualProvider = report?.provider ?? runProvider;
  const preview = Boolean(selectedModel && selectedProvider &&
    (selectedModel.toLowerCase() !== actualModel?.toLowerCase() ||
      selectedProvider.toLowerCase() !== actualProvider?.toLowerCase()));
  const displayModel = preview ? selectedModel : actualModel;
  const displayProvider = preview ? selectedProvider : actualProvider;
  const provider = displayProvider?.trim().toLowerCase();
  const model = displayModel?.trim().toLowerCase();
  const discoveredWindow = useSyncExternalStore(subscribeToModelWindows, () =>
    provider && model ? readModelWindow(provider, model) : undefined,
  );
  const bundledWindow = MODEL_CATALOG.find((entry) => entry.provider === provider && entry.id === model)?.contextWindow;

  useEffect(() => {
    if (!open || liveSnapshot || !dir) return;
    let alive = true;
    void harnessContextReport(
      dir,
      threadId,
      modelId ?? undefined,
      sessionId,
      displayProvider ?? undefined,
    )
      .then((rep) => {
        if (alive && (!sessionId || rep.session_id === sessionId)) setFetched({ scope, data: rep });
      })
      .catch(() => undefined);
    return () => { alive = false; };
  }, [open, liveSnapshot, dir, threadId, sessionId, modelId, scope, displayProvider]);

  const data = preview ? undefined : report;
  const reportedWindow = data?.context_window || undefined;
  const reportEstimated = data?.context_window_estimated ?? false;
  const knownWindow = discoveredWindow ?? bundledWindow;
  // A discovered or bundled window beats the report's conservative estimated
  // fallback; an unestimated report stays authoritative for its own model.
  const effectiveWindow = reportEstimated
    ? knownWindow ?? reportedWindow
    : reportedWindow ?? knownWindow;
  const estimated = reportEstimated && knownWindow === undefined;
  const promptUsed = preview ? undefined : used || data?.last_prompt_tokens || undefined;
  const outputUsed = preview ? undefined : output ?? data?.last_completion_tokens;
  const totalUsed = preview ? undefined : total ?? data?.last_total_tokens;
  const estSections = (data?.sections ?? []).filter((s) => s.tokens_est > 0);
  const sectionsSum = estSections.reduce((acc, s) => acc + s.tokens_est, 0);
  const activeTokens = promptUsed ?? (sectionsSum || data?.estimated_context_tokens || undefined);
  const percent = activeTokens === undefined || !effectiveWindow
    ? undefined
    : Math.min(100, Math.max(0, Math.round((activeTokens / effectiveWindow) * 100)));
  const cachedTokens = data?.last_cached_tokens ?? 0;
  const barDenominator = Math.max(1, sectionsSum || activeTokens || 1);
  const level =
    percent === undefined ? 'unknown' : percent >= 90 ? 'critical' : percent >= 75 ? 'high' : 'normal';
  // 48 small pixels form a three-row meter. Lit pixels take the color of the
  // context section they represent, so the bar is a compact colorful map of
  // what is filling the window. Even 1% lights one cell.
  const PIXEL_COUNT = 48;
  const litPixels =
    percent === undefined ? 0 : percent > 0 ? Math.max(1, Math.round((percent / 100) * PIXEL_COUNT)) : 0;
  const litColors: string[] = [];
  if (litPixels > 0) {
    if (estSections.length > 0 && sectionsSum > 0) {
      const bounds: number[] = [];
      let cumulative = 0;
      for (const section of estSections) {
        cumulative += section.tokens_est / sectionsSum;
        bounds.push(cumulative);
      }
      for (let i = 0; i < litPixels; i += 1) {
        const position = (i + 0.5) / litPixels;
        const index = bounds.findIndex((bound) => position <= bound + 1e-9);
        const section = estSections[index < 0 ? estSections.length - 1 : index];
        litColors.push(SECTION_COLORS[section.id] ?? 'var(--accent)');
      }
    } else {
      const palette = ['var(--accent)', 'var(--info)', 'var(--success)', 'var(--warning)'];
      for (let i = 0; i < litPixels; i += 1) litColors.push(palette[i % palette.length]);
    }
  }
  const usageLabel =
    percent === undefined
      ? 'Context usage details'
      : `Context usage: ${estimated || promptUsed === undefined ? 'about ' : ''}${percent}%`;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="haru-context-trigger"
          aria-label={usageLabel}
          title={usageLabel}
        >
          <span className="haru-context-trigger-label">Context</span>
          <span className="haru-context-pixels" data-level={level} aria-hidden="true">
            {Array.from({ length: PIXEL_COUNT }, (_, index) => {
              const lit = index < litPixels;
              return (
                <span
                  key={index}
                  className="haru-context-pixel"
                  data-lit={lit || undefined}
                  style={lit ? { background: litColors[index] } : undefined}
                />
              );
            })}
          </span>
        </button>
      </PopoverTrigger>
      <PopoverContent className="haru-context-card" sideOffset={8} align="end">
        <div className="haru-context-top">
          <div className="haru-context-titles">
            <span className="haru-context-label">{displayModel ?? 'Context Inspector'}</span>
            <span className="haru-context-sub">
              {displayProvider ? `${displayProvider} · ` : ''}
              {preview ? 'Selected for the next run' : data?.turn ? `Turn ${data.turn}` : 'Last model request'}
              {cachedTokens > 0 ? ` · ${formatTokens(cachedTokens)} cached` : ''}
            </span>
          </div>
          <div className="haru-context-tabs" role="tablist" aria-label="Context views">
            {(['overview', 'tools', 'history'] as const).map((id) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={tab === id}
                data-active={tab === id || undefined}
                className="haru-context-tab"
                onClick={() => setTab(id)}
              >
                {id[0].toUpperCase() + id.slice(1)}
              </button>
            ))}
          </div>
        </div>

        <div className="haru-context-hero">
          <div className="haru-context-hero-nums">
            <strong className="haru-context-big">{activeTokens !== undefined ? formatTokens(activeTokens) : '—'}</strong>
            <span className="haru-context-of">
              {effectiveWindow ? `of ${estimated ? '~' : ''}${formatTokens(effectiveWindow)} tokens` : 'tokens · window unavailable'}
            </span>
          </div>
          {percent !== undefined && <span className="haru-context-pct">{percent}%</span>}
        </div>

        <div className="haru-context-segbar" aria-label="Context window breakdown">
          {estSections.length > 0 ? (
            estSections.map((section) => {
              const w = Math.max(2, Math.round((section.tokens_est / barDenominator) * (percent ?? 50)));
              return (
                <span
                  key={section.id}
                  className="haru-context-seg"
                  title={`${section.label}: ~${formatTokens(section.tokens_est)} tok`}
                  style={{ width: `${w}%`, background: SECTION_COLORS[section.id] ?? 'var(--accent)' }}
                />
              );
            })
          ) : (
            <span
              className="haru-context-seg"
              style={{ width: `${percent ?? 0}%`, background: 'var(--accent)' }}
            />
          )}
        </div>

        {tab === 'overview' && (
          <>
            {estSections.length > 0 ? (
              <ul className="haru-context-breakdown">
                {estSections.map((section) => {
                  const share = Math.round((section.tokens_est / barDenominator) * 100);
                  return (
                    <li key={section.id} className="haru-context-row">
                      <span
                        className="haru-context-dot"
                        style={{ background: SECTION_COLORS[section.id] ?? 'var(--accent)' }}
                        aria-hidden="true"
                      />
                      <span className="haru-context-row-label">{section.label}</span>
                      <span className="haru-context-row-val">{formatTokens(section.tokens_est)}</span>
                      <span className="haru-context-row-pct">{share}%</span>
                    </li>
                  );
                })}
              </ul>
            ) : (
              <dl className="haru-context-details">
                <dt>Input tokens</dt><dd>{preview ? 'No request yet' : promptUsed === undefined ? 'Unavailable' : formatTokens(promptUsed)}</dd>
                {outputUsed !== undefined && <><dt>Output tokens</dt><dd>{formatTokens(outputUsed)}</dd></>}
                {totalUsed !== undefined && <><dt>Total request tokens</dt><dd>{formatTokens(totalUsed)}</dd></>}
                <dt>{estimated ? 'Estimated window' : 'Model window'}</dt>
                <dd>{effectiveWindow ? formatTokens(effectiveWindow) : 'Unavailable'}</dd>
              </dl>
            )}

            <div className="haru-context-footer-metrics">
              <div>
                <span>Output</span>
                <strong>{output !== undefined ? formatTokens(output) : formatTokens(data?.last_completion_tokens ?? 0)}</strong>
              </div>
              <div>
                <span>Tools loaded</span>
                <strong>{data?.loaded_tools?.total ?? '—'}</strong>
              </div>
              <div>
                <span>Messages</span>
                <strong>{data?.history_count ?? data?.messages?.length ?? '—'}</strong>
              </div>
            </div>
          </>
        )}

        {tab === 'tools' && (
          <div className="haru-context-scroll">
            {data?.loaded_tools?.names?.length ? (
              <>
                {Boolean(data.loaded_tools.deferred_loaded?.length) && (
                  <div className="haru-context-meta-line">
                    <span>Deferred loaded via tool_search: {data.loaded_tools.deferred_loaded!.join(', ')}</span>
                  </div>
                )}
                <div className="haru-context-tool-grid">
                  {data.loaded_tools.names.map((name) => (
                    <code key={name} className="haru-context-tool-chip">{name}</code>
                  ))}
                </div>
              </>
            ) : (
              <p className="haru-context-empty">Active tool schemas populate on the next request.</p>
            )}
          </div>
        )}

        {tab === 'history' && (
          <div className="haru-context-scroll">
            {data?.messages?.length ? (
              <ul className="haru-context-msg-list">
                {data.messages.map((m) => (
                  <li key={m.index} className="haru-context-msg-item">
                    <div className="haru-context-msg-head">
                      <span className="haru-context-msg-role">{m.role}</span>
                      <span>~{formatTokens(m.tokens_est)} tok</span>
                    </div>
                    <p className="haru-context-msg-preview">{m.preview}</p>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="haru-context-empty">No history turns captured yet.</p>
            )}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

export function formatTokens(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '0';
  if (value < 1000) return String(Math.round(value));
  if (value < 1_000_000) {
    const k = value / 1000;
    return `${k >= 100 ? Math.round(k) : k.toFixed(1)}k`;
  }
  return `${(value / 1_000_000).toFixed(1)}M`;
}
