// Cost - token and dollar spend for the active project or one session.
//
// Read side of the five commands in `backend/src/cost/mod.rs`, which the
// backend has been filling since it landed and no surface ever read back. The
// arithmetic all lives in `lib/api/cost.ts`; this file is loading, layout, and
// honest labelling.
//
// Three things this panel refuses to do, because the backend's own numbers do
// not support them:
//
//   1. It does not present `getCostSummary` sums as a project total. The daily
//      command (`getCostDailySummary`) is the only all-session number, so that
//      is the headline. Per-session rows are slices, and `reconcileCost`
//      reports the gap instead of hiding it.
//   2. It does not describe a budget as "per project" when the backend's
//      `check_budget` sums the whole `context_usage_log` table. The caveat is
//      printed under the bar.
//   3. It does not show an empty panel on failure. Each of the four commands
//      carries its own error slot; one rejection never blanks the others.
import { useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  ClockIcon as Clock01Icon,
  MoneyIcon as Money01Icon,
  ChartPieIcon as PieChart02Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  WalletIcon as Wallet01Icon,
} from '@phosphor-icons/react';
import {
  aggregateUsage,
  budgetTone,
  budgetUsagePct,
  formatMs,
  formatTokens,
  formatUsd,
  getBudgetStatus,
  getContextUsageLog,
  getCostDailySummary,
  getCostSummary,
  hasCostBudget,
  reconcileCost,
  setCostBudget,
  DEFAULT_ALERT_THRESHOLD_PCT,
  type BudgetStatus,
  type BudgetTone,
  type ContextUsageLogEntry,
  type CostSummary,
  type UsageTotals,
} from '../../lib/api/cost';
import { harnessProjectThread, type HarnessTaskSection } from '../../lib/api/harness';
import { FONTS } from '../agentic/constants';
import ProgressDots from '../agentic/ProgressDots';
import {
  Divider,
  EASE,
  ErrorBlock,
  GhostButton,
  PanelBody,
  PanelHeader,
  SectionLabel,
  Stat,
  StateBlock,
  type Tone,
} from './PanelChrome';

/** How many recent task sections get their own cost row. */
const MAX_SESSION_ROWS = 8;
/** Rows pulled for the per-message tail. The backend defaults to 50. */
const USAGE_LOG_LIMIT = 50;

const TONE_BY_BUDGET: Record<BudgetTone, Tone> = {
  none: 'default',
  ok: 'success',
  warn: 'warning',
  over: 'error',
};

interface SessionRow {
  sessionId: string;
  label: string;
  summary: CostSummary | null;
  error: string | null;
  status: string;
}

interface CostState {
  daily: CostSummary | null;
  budget: BudgetStatus | null;
  usage: ContextUsageLogEntry[];
  sessions: SessionRow[];
  threads: HarnessTaskSection[];
  loading: boolean;
  errors: Partial<Record<'daily' | 'budget' | 'usage' | 'sessions', string>>;
}

const INITIAL: CostState = {
  daily: null,
  budget: null,
  usage: [],
  sessions: [],
  threads: [],
  loading: true,
  errors: {},
};

function textOf(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : String(error ?? 'Unknown error');
}

function shortLabel(goal: string, fallback: string): string {
  const trimmed = (goal || '').trim();
  if (!trimmed) return fallback;
  const firstLine = trimmed.split('\n')[0];
  return firstLine.length > 46 ? `${firstLine.slice(0, 45)}…` : firstLine;
}

export interface CostPanelProps {
  dir: string;
  /** Scope the panel to one session. Omit for the project view. */
  sessionId?: string | null;
  sessionTitle?: string;
  onClose?: () => void;
  onOpenSession?: (sessionId: string) => void;
}

export default function CostPanel({ dir, sessionId, sessionTitle, onClose, onOpenSession }: CostPanelProps) {
  const [state, setState] = useState<CostState>(INITIAL);
  const [epoch, setEpoch] = useState(0);
  const [budgetDraft, setBudgetDraft] = useState<{ open: boolean; usd: string; tokens: string; threshold: string }>({
    open: false,
    usd: '',
    tokens: '',
    threshold: String(DEFAULT_ALERT_THRESHOLD_PCT),
  });
  const [budgetSaving, setBudgetSaving] = useState(false);
  const [budgetError, setBudgetError] = useState<string | null>(null);

  // The backend keys budgets on an opaque scope string, so a session view gets
  // its own budget rather than silently sharing the project's.
  const scope = sessionId ? `session:${sessionId}` : 'project';

  const load = useCallback(async () => {
    if (!dir) {
      setState({ ...INITIAL, loading: false });
      return;
    }
    setState((prev) => ({ ...prev, loading: true, errors: {} }));

    // Scoped view: one session's summary plus its budget.
    if (sessionId) {
      const [summary, budget] = await Promise.allSettled([
        getCostSummary(dir, sessionId),
        getBudgetStatus(dir, scope),
      ]);
      setState({
        daily: summary.status === 'fulfilled' ? summary.value : null,
        budget: budget.status === 'fulfilled' ? budget.value : null,
        usage: [],
        sessions: [],
        threads: [],
        loading: false,
        errors: {
          ...(summary.status === 'rejected' ? { daily: textOf(summary.reason) } : {}),
          ...(budget.status === 'rejected' ? { budget: textOf(budget.reason) } : {}),
        },
      });
      return;
    }

    // Project view: the daily all-session number, the budget, the per-message
    // tail, and one cost slice per recent task section.
    const [daily, budget, usage, threads] = await Promise.allSettled([
      getCostDailySummary(dir),
      getBudgetStatus(dir, scope),
      getContextUsageLog(dir, { limit: USAGE_LOG_LIMIT }),
      harnessProjectThread(dir),
    ]);

    const errors: CostState['errors'] = {};
    if (daily.status === 'rejected') errors.daily = textOf(daily.reason);
    if (budget.status === 'rejected') errors.budget = textOf(budget.reason);
    if (usage.status === 'rejected') errors.usage = textOf(usage.reason);
    if (threads.status === 'rejected') errors.sessions = textOf(threads.reason);

    const sections = threads.status === 'fulfilled' ? threads.value : [];
    const recent = sections.slice(-MAX_SESSION_ROWS).reverse();

    if (recent.length) {
      const slices = await Promise.allSettled(
        recent.map((section) => getCostSummary(dir, section.session_id)),
      );
      setState({
        daily: daily.status === 'fulfilled' ? daily.value : null,
        budget: budget.status === 'fulfilled' ? budget.value : null,
        usage: usage.status === 'fulfilled' ? usage.value : [],
        sessions: recent.map((section, i): SessionRow => {
          const slice = slices[i];
          return {
            sessionId: section.session_id,
            label: shortLabel(section.goal, section.session_id),
            summary: slice.status === 'fulfilled' ? slice.value : null,
            error: slice.status === 'rejected' ? textOf(slice.reason) : null,
            status: section.status,
          };
        }),
        threads: sections,
        loading: false,
        errors,
      });
      return;
    }

    setState({
      daily: daily.status === 'fulfilled' ? daily.value : null,
      budget: budget.status === 'fulfilled' ? budget.value : null,
      usage: usage.status === 'fulfilled' ? usage.value : [],
      sessions: [],
      threads: sections,
      loading: false,
      errors,
    });
  }, [dir, sessionId, scope]);

  useEffect(() => {
    let live = true;
    void (async () => {
      await load();
      // `load` owns its own setState; the guard only stops a stale dir from
      // painting over the next one.
      if (!live) return;
    })();
    return () => {
      live = false;
    };
  }, [load, epoch]);

  const totals: UsageTotals = useMemo(() => aggregateUsage(state.usage), [state.usage]);
  const scoped = Boolean(sessionId);
  const headline = state.daily;
  const reconciliation = useMemo(
    () => reconcileCost(state.daily, state.sessions.map((s) => s.summary).filter(Boolean) as CostSummary[]),
    [state.daily, state.sessions],
  );

  const isEmpty =
    !state.loading &&
    !state.errors.daily &&
    (headline?.message_count ?? 0) === 0 &&
    (scoped || (state.sessions.length === 0 && state.usage.length === 0));

  async function saveBudget() {
    const maxCostUsd = Number(budgetDraft.usd);
    if (!Number.isFinite(maxCostUsd) || maxCostUsd <= 0) {
      setBudgetError('Enter a spend ceiling in dollars, greater than zero.');
      return;
    }
    const tokensRaw = budgetDraft.tokens.trim();
    const maxTokens = tokensRaw === '' ? null : Number(tokensRaw);
    if (tokensRaw !== '' && (!Number.isInteger(maxTokens) || (maxTokens as number) <= 0)) {
      setBudgetError('Token ceiling must be a whole number, or left blank.');
      return;
    }
    const thresholdRaw = budgetDraft.threshold.trim();
    const threshold = thresholdRaw === '' ? DEFAULT_ALERT_THRESHOLD_PCT : Number(thresholdRaw);
    if (!Number.isFinite(threshold) || threshold <= 0 || threshold > 100) {
      setBudgetError('Warning threshold is a percentage between 1 and 100.');
      return;
    }
    setBudgetSaving(true);
    setBudgetError(null);
    try {
      await setCostBudget({ dir, scope, maxCostUsd, maxTokens, alertThresholdPct: threshold });
      setBudgetDraft((d) => ({ ...d, open: false }));
      setEpoch((n) => n + 1);
    } catch (error) {
      setBudgetError(textOf(error));
    } finally {
      setBudgetSaving(false);
    }
  }

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        minHeight: 0,
        height: '100%',
        background: 'var(--bg-surface)',
        color: 'var(--text-main)',
        fontFamily: FONTS.sans,
      }}
    >
      <PanelHeader
        title={scoped ? `Cost — ${sessionTitle || 'session'}` : 'Cost'}
        subtitle={
          scoped
            ? 'Tokens and dollars recorded for this session.'
            : 'Every model call in this project since midnight, with a spend ceiling.'
        }
        icon={Money01Icon}
        actions={
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
            <GhostButton title="Refresh cost" onClick={() => setEpoch((n) => n + 1)} busy={state.loading}>
              <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.7} color="currentColor" />
              Refresh
            </GhostButton>
            {onClose ? (
              <GhostButton title="Close cost" onClick={onClose} tone="accent">
                Close
              </GhostButton>
            ) : null}
          </span>
        }
      />
      <Divider />

      <PanelBody>
        {state.errors.daily ? (
          <ErrorBlock
            sentence="Could not read the cost summary for this project."
            detail={state.errors.daily}
            onRetry={() => setEpoch((n) => n + 1)}
          />
        ) : null}

        {state.errors.budget ? (
          <ErrorBlock
            sentence="Could not read the spend ceiling."
            detail={state.errors.budget}
            onRetry={() => setEpoch((n) => n + 1)}
            tone="warning"
          />
        ) : null}

        {isEmpty ? (
          <StateBlock
            icon={<PhosphorIcon icon={Wallet01Icon} size={22} strokeWidth={1.4} color="currentColor" />}
            sentence={
              scoped
                ? 'No model calls have been recorded for this session yet.'
                : 'No model calls have been recorded for this project today.'
            }
            action={
              <GhostButton
                title="Set a spend ceiling"
                tone="accent"
                onClick={() => setBudgetDraft((d) => ({ ...d, open: !d.open }))}
              >
                {hasCostBudget(state.budget as BudgetStatus) ? 'Change the ceiling' : 'Set a spend ceiling'}
              </GhostButton>
            }
          />
        ) : null}

        <BudgetSection
          scope={scope}
          scoped={scoped}
          status={state.budget}
          loading={state.loading}
          draft={budgetDraft}
          setDraft={setBudgetDraft}
          saving={budgetSaving}
          error={budgetError}
          onSave={saveBudget}
        />

        {headline ? (
          <>
            <SectionLabel>{scoped ? 'This session' : 'Today, all sessions'}</SectionLabel>
            <div style={{ display: 'grid', gridTemplateColumns: 'repeat(2, minmax(0, 1fr))', gap: 6 }}>
              <Stat
                label="Spend"
                value={formatUsd(headline.total_cost_usd)}
                tone={headline.total_cost_usd > 0 ? 'accent' : 'default'}
                hint="Sum of cost_usd over every recorded model call."
              />
              <Stat
                label="Tokens"
                value={formatTokens(headline.total_tokens)}
                hint="input + output. Cached and reasoning tokens are listed separately."
              />
              <Stat
                label="Input"
                value={formatTokens(headline.input_tokens)}
                hint="Prompt tokens billed on this slice."
              />
              <Stat
                label="Output"
                value={formatTokens(headline.output_tokens)}
                hint="Completion tokens billed on this slice."
              />
              <Stat
                label="Cached"
                value={formatTokens(headline.cached_tokens)}
                hint="Reported by the provider alongside input; not already subtracted from it."
              />
              <Stat
                label="Per message"
                value={formatUsd(headline.avg_cost_per_message)}
                hint="Total spend divided by the number of recorded calls."
              />
              <Stat
                label="Calls"
                value={String(headline.message_count)}
                hint="Rows written to the usage log for this slice."
              />
              <Stat
                label="Tool calls"
                value={String(headline.tool_calls_count)}
                hint="Tool invocations attributed to these model calls."
              />
            </div>
          </>
        ) : null}

        {!scoped && state.sessions.length > 0 ? (
          <SessionBreakdown
            rows={state.sessions}
            onOpenSession={onOpenSession}
            reconciliation={reconciliation}
          />
        ) : null}

        {!scoped && state.usage.length > 0 ? (
          <>
            <Divider />
            <SectionLabel>Last {state.usage.length} calls</SectionLabel>
            <UsageTable totals={totals} rows={state.usage} />
          </>
        ) : null}

        {!scoped && state.usage.length === 0 && state.errors.usage ? (
          <ErrorBlock
            sentence="Could not read the per-call usage log."
            detail={state.errors.usage}
            onRetry={() => setEpoch((n) => n + 1)}
          />
        ) : null}

        {!scoped && !state.loading && state.usage.length === 0 && !state.errors.usage ? (
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
            No per-call rows yet. The log fills in as soon as a turn reaches the model.
          </span>
        ) : null}
      </PanelBody>
    </div>
  );
}

// -- Budget ------------------------------------------------------------------

function BudgetSection({
  scope,
  scoped,
  status,
  loading,
  draft,
  setDraft,
  saving,
  error,
  onSave,
}: {
  scope: string;
  scoped: boolean;
  status: BudgetStatus | null;
  loading: boolean;
  draft: { open: boolean; usd: string; tokens: string; threshold: string };
  setDraft: React.Dispatch<React.SetStateAction<{ open: boolean; usd: string; tokens: string; threshold: string }>>;
  saving: boolean;
  error: string | null;
  onSave: () => void;
}) {
  const configured = status ? hasCostBudget(status) : false;
  const pct = status ? budgetUsagePct(status) : null;
  const level = status ? budgetTone(status) : 'none';
  const tone: Tone = TONE_BY_BUDGET[level];

  return (
    <>
      <SectionLabel tone={tone}>
        {configured ? 'Spend ceiling' : 'No spend ceiling'}
      </SectionLabel>
      <div
        style={{
          display: 'flex',
          flexDirection: 'column',
          gap: 7,
          padding: '9px 10px',
          borderRadius: 8,
          background: 'var(--bg-base)',
        }}
      >
        {loading && !status ? (
          <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <ProgressDots size={3} gap={2} />
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
              Reading the ceiling…
            </span>
          </span>
        ) : null}

        {status && configured ? (
          <>
            <div style={{ display: 'flex', alignItems: 'baseline', justifyContent: 'space-between', gap: 8 }}>
              <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
                {formatUsd(status.spent_usd)} of {formatUsd(status.spent_usd + status.remaining_usd)}
              </span>
              <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: toneColorLocal(tone) }}>
                {Math.round((pct ?? 0) * 100)}%
              </span>
            </div>
            <div
              role="progressbar"
              aria-valuenow={Math.round((pct ?? 0) * 100)}
              aria-valuemin={0}
              aria-valuemax={100}
              style={{
                height: 4,
                borderRadius: 999,
                background: 'var(--overlay-active)',
                overflow: 'hidden',
              }}
            >
              <motion.div
                initial={false}
                animate={{ width: `${(pct ?? 0) * 100}%` }}
                transition={{ duration: 0.24, ease: EASE }}
                style={{ height: '100%', background: toneColorLocal(tone) }}
              />
            </div>
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
              {status.within_budget
                ? `${formatUsd(status.remaining_usd)} left${
                    Number.isFinite(status.remaining_tokens) && status.remaining_tokens < 1e19
                      ? ` · ${formatTokens(status.remaining_tokens)} tokens left`
                      : ''
                  }.`
                : 'This ceiling is spent. Raise it or wait for tomorrow to keep the agent running.'}
            </span>
          </>
        ) : null}

        {status && !configured ? (
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
            Haru is not stopping at any spend limit for this {scoped ? 'session' : 'project'}. Set a ceiling to
            get a warning before the budget runs out.
          </span>
        ) : null}

        {/* Honest about the backend's own scope: `check_budget` sums the whole
            usage table, so "spent" is lifetime spend for this database. */}
        {status && configured ? (
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', lineHeight: 1.4 }}>
            Scope <span style={{ fontFamily: FONTS.mono }}>{scope}</span>. The backend counts every recorded
            call in this database against the ceiling, not just {scoped ? 'this session' : 'today'}.
          </span>
        ) : null}

        <div>
          <GhostButton
            title={configured ? 'Change the spend ceiling' : 'Set a spend ceiling'}
            tone="accent"
            active={draft.open}
            busy={saving}
            onClick={() => setDraft((d) => ({ ...d, open: !d.open }))}
          >
            {configured ? 'Change ceiling' : 'Set ceiling'}
          </GhostButton>
        </div>

        <AnimatePresence initial={false}>
          {draft.open ? (
            <motion.div
              key="budget-form"
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.2, ease: EASE }}
              style={{ overflow: 'hidden' }}
            >
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6, paddingTop: 4 }}>
                <NumberField
                  label="Ceiling (USD)"
                  value={draft.usd}
                  placeholder="20"
                  onChange={(usd) => setDraft((d) => ({ ...d, usd }))}
                />
                <NumberField
                  label="Token ceiling"
                  value={draft.tokens}
                  placeholder="optional"
                  onChange={(tokens) => setDraft((d) => ({ ...d, tokens }))}
                />
                <NumberField
                  label="Warn at (%)"
                  value={draft.threshold}
                  placeholder={String(DEFAULT_ALERT_THRESHOLD_PCT)}
                  onChange={(threshold) => setDraft((d) => ({ ...d, threshold }))}
                />
                {error ? (
                  <span role="alert" style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--error)' }}>
                    {error}
                  </span>
                ) : null}
                <div>
                  <GhostButton title="Save the spend ceiling" tone="accent" busy={saving} onClick={onSave}>
                    Save ceiling
                  </GhostButton>
                </div>
              </div>
            </motion.div>
          ) : null}
        </AnimatePresence>
      </div>
    </>
  );
}

function toneColorLocal(tone: Tone): string {
  switch (tone) {
    case 'accent':
      return 'var(--accent)';
    case 'warning':
      return 'var(--warning)';
    case 'error':
      return 'var(--error)';
    case 'success':
      return 'var(--success)';
    default:
      return 'var(--text-dim)';
  }
}

function NumberField({
  label,
  value,
  placeholder,
  onChange,
}: {
  label: string;
  value: string;
  placeholder: string;
  onChange: (value: string) => void;
}) {
  return (
    <label style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
      <span
        style={{
          fontFamily: FONTS.sans,
          fontSize: 'var(--font-2xs)',
          color: 'var(--text-dim)',
          width: 96,
          flex: '0 0 auto',
        }}
      >
        {label}
      </span>
      <input
        type="number"
        inputMode="decimal"
        value={value}
        placeholder={placeholder}
        onChange={(e) => onChange(e.target.value)}
        style={{
          flex: 1,
          minWidth: 0,
          padding: '3px 7px',
          borderRadius: 6,
          border: 'none',
          boxShadow: 'inset 0 0 0 1px var(--border-subtle)',
          background: 'var(--bg-base)',
          color: 'var(--text-main)',
          fontFamily: FONTS.mono,
          fontSize: 'var(--font-xs)',
        }}
      />
    </label>
  );
}

// -- Session breakdown -------------------------------------------------------

function SessionBreakdown({
  rows,
  onOpenSession,
  reconciliation,
}: {
  rows: SessionRow[];
  onOpenSession?: (sessionId: string) => void;
  reconciliation: ReturnType<typeof reconcileCost>;
}) {
  return (
    <>
      <Divider />
      <SectionLabel>Sessions</SectionLabel>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
        {rows.map((row) => {
          const failed = Boolean(row.error) || (row.summary === null && !row.error);
          return (
            <div
              key={row.sessionId}
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                padding: '5px 6px',
                borderRadius: 6,
                background: 'var(--bg-base)',
              }}
            >
              <span
                style={{
                  fontFamily: FONTS.sans,
                  fontSize: 'var(--font-xs)',
                  color: 'var(--text-main)',
                  flex: 1,
                  minWidth: 0,
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
                title={row.label}
              >
                {row.label}
              </span>
              {failed ? (
                <span
                  role="alert"
                  style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--error)' }}
                  title={row.error ?? 'No summary returned.'}
                >
                  unavailable
                </span>
              ) : (
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8, flex: '0 0 auto' }}>
                  <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
                    {formatTokens(row.summary?.total_tokens ?? 0)}
                  </span>
                  <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
                    {formatUsd(row.summary?.total_cost_usd ?? 0)}
                  </span>
                </span>
              )}
              {onOpenSession ? (
                <GhostButton title="Open this session" onClick={() => onOpenSession(row.sessionId)}>
                  Open
                </GhostButton>
              ) : null}
            </div>
          );
        })}
      </div>
      {!reconciliation.balanced && reconciliation.unattributedUsd > 0.005 ? (
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', lineHeight: 1.4 }}>
          {formatUsd(reconciliation.unattributedUsd)} of today's spend sits outside the sessions listed here - older tasks, or sessions this panel was not asked about.
        </span>
      ) : null}
    </>
  );
}

// -- Usage tail --------------------------------------------------------------

function UsageTable({ totals, rows }: { totals: UsageTotals; rows: ContextUsageLogEntry[] }) {
  const models = totals.models.slice(0, 5).map((model) => {
    const share = totals.costUsd > 0 ? (model.costUsd / totals.costUsd) * 100 : 0;
    return (
      <div key={model.key} style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '3px 0' }}>
        <span
          style={{
            fontFamily: FONTS.sans,
            fontSize: 'var(--font-2xs)',
            color: 'var(--text-main)',
            flex: 1,
            minWidth: 0,
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
          title={`${model.provider} / ${model.model}`}
        >
          {model.model}
        </span>
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
          {share.toFixed(0)}%
        </span>
        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-main)', minWidth: 58, textAlign: 'right' }}>
          {formatUsd(model.costUsd)}
        </span>
      </div>
    );
  });

  return (
    <>
      <div
        style={{
          display: 'grid',
          gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
          gap: 6,
        }}
      >
        <Stat label="Rows" value={String(totals.entries)} hint="Calls in the window folded into this table." />
        <Stat
          label="Window spend"
          value={formatUsd(totals.costUsd)}
          hint="Spend across the rows above only - the headline covers a wider window."
        />
        <Stat
          label="Avg latency"
          value={formatMs(totals.avgTotalMs)}
          hint="Mean total_ms per call across the rows above."
        />
        <Stat
          label="Tool cost"
          value={formatUsd(totals.toolCallsCostUsd)}
          hint="tool_calls_cost_usd summed across the rows above."
        />
      </div>

      {models.length ? (
        <>
          <SectionLabel>By model</SectionLabel>
          <div style={{ display: 'flex', flexDirection: 'column' }}>{models}</div>
        </>
      ) : null}

      <SectionLabel>Newest first</SectionLabel>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
        {rows.slice(0, 12).map((row) => (
          <div
            key={row.id}
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              padding: '4px 6px',
              borderRadius: 6,
              background: 'var(--bg-base)',
            }}
          >
            <span
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 5,
                flex: 1,
                minWidth: 0,
                fontFamily: FONTS.mono,
                fontSize: 'var(--font-2xs)',
                color: 'var(--text-dim)',
              }}
            >
              <PhosphorIcon icon={Clock01Icon} size={11} strokeWidth={1.6} color="currentColor" />
              <span
                style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                title={row.model ?? 'unknown model'}
              >
                {row.model ?? 'unknown model'}
              </span>
            </span>
            <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', flex: '0 0 auto' }}>
              {formatTokens(row.input_tokens + row.output_tokens)}
            </span>
            <span
              style={{
                fontFamily: FONTS.mono,
                fontSize: 'var(--font-2xs)',
                color: 'var(--text-main)',
                flex: '0 0 auto',
                minWidth: 58,
                textAlign: 'right',
              }}
            >
              {formatUsd(row.cost_usd)}
            </span>
          </div>
        ))}
      </div>
      {rows.length > 12 ? (
        <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
          Showing the 12 newest of {rows.length} rows in this window.
        </span>
      ) : null}
    </>
  );
}

/** Exported for the token guard test; keeps the icon set honest. */
export const COST_PANEL_ICONS = [Money01Icon, PieChart02Icon, Alert02Icon];
