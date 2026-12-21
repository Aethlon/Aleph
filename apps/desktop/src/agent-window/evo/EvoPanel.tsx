import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ActivityIcon,
  ArrowClockwiseIcon as RefreshIcon,
  ArrowLeftIcon,
  ArrowUUpLeftIcon,
  CheckIcon,
  PlayIcon,
  ShareNetworkIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  evoEpisodes,
  evoEvolve,
  evoHistory,
  evoIntelligence,
  evoProposalDecide,
  evoRecordOutcome,
  evoSupervisorControl,
  evoRollback,
  evoShareSkill,
  evoSkills,
  evoStatus,
  evoStrategies,
  type EvoBenchmarkSummary,
  type EvoEpisode,
  type EvoGenome,
  type EvoHistoryEntry,
  type EvoIntelligence,
  type EvoProposal,
  type EvoSkill,
  type EvoStatus,
  type EvoStrategy,
} from './api';
import { useEvoStore } from './evoStore';
import { EvoCloudSection } from './EvoCloudSection';
import './evo-panel.css';

export interface EvoPanelProps {
  open: boolean;
  onClose: () => void;
  /** Normalized project directory EVO scopes to. Falls back to `.`. */
  dir?: string;
  /** Optional Crew bot scope to inspect. */
  botId?: string | null;
  /** Open thread id (kept for callers; dynamic goal now lives in session details). */
  threadId?: string | null;
  /** Optional section to bring into view when opened from a notice or card. */
  focus?: 'history' | 'proposals' | 'guidance' | null;
  /** Open a thread linked to an episode. */
  onOpenThread?: (threadId: string, dir?: string | null) => void;
}

type BusyAction = 'evolve' | 'rollback' | null;

export function formatEvoScore(score: number): string {
  return Number.isFinite(score) ? score.toFixed(2) : '—';
}

export function formatEvoTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? '—' : date.toLocaleString();
}

export function evoErrorText(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  if (typeof error === 'string' && error.trim()) return error;
  return 'EVO request failed.';
}

function relativeEvoTime(ms: number, now = Date.now()): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  const seconds = Math.max(0, Math.floor((now - ms) / 1000));
  if (seconds < 45) return 'just now';
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${Math.max(1, minutes)}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

function signedDelta(value: number): string {
  return `${value >= 0 ? '+' : ''}${value.toFixed(2)}`;
}

function verdictLabel(verdict: string): string {
  switch (verdict) {
    case 'promoted':
      return 'promoted';
    case 'rollback':
      return 'rolled back';
    case 'auto_rollback':
      return 'auto-rolled back';
    case 'regressed':
      return 'regressed';
    case 'rejected':
      return 'rejected';
    default:
      return verdict.replace(/_/g, ' ');
  }
}

function genomeRows(genome?: EvoGenome | null): { label: string; value: string }[] {
  if (!genome) return [];
  const skills = Array.isArray(genome.skills) && genome.skills.length > 0
    ? genome.skills.join(', ')
    : 'none';
  const routing = genome.model_routing ?? {};
  return [
    { label: 'Planning', value: genome.planning?.strategy ?? '—' },
    {
      label: 'Context',
      value: `${genome.context?.strategy ?? '—'} · max_tokens ${genome.context?.max_tokens ?? '—'}`,
    },
    {
      label: 'Execution',
      value: `parallel_tools=${String(Boolean(genome.execution?.parallel_tools))} · code_mode ${genome.execution?.code_mode ?? '—'}`,
    },
    {
      label: 'Recovery',
      value: `max_retries ${genome.recovery?.max_retries ?? '—'} · ${genome.recovery?.strategy ?? '—'}`,
    },
    {
      label: 'Verification',
      value: `${genome.verification?.strategy ?? '—'} · full_suite_fallback=${String(Boolean(genome.verification?.full_suite_fallback))}`,
    },
    { label: 'Skills', value: skills },
    {
      label: 'Model routing',
      value: `default ${routingValue(routing.default_model)} · fast ${routingValue(routing.fast_model)} · deep ${routingValue(routing.deep_model)}`,
    },
  ];
}

function HistoryEntryRow({
  entry,
  highlighted,
}: {
  entry: EvoHistoryEntry;
  highlighted: boolean;
}) {
  return (
    <li className={`haw-evo-history-item${highlighted ? ' is-highlighted' : ''}`}>
      <div className="haw-evo-history-head">
        <span className="haw-evo-chip" data-status={entry.verdict}>
          {verdictLabel(entry.verdict)}
        </span>
        <span className="haw-evo-version">v{entry.version}</span>
        <time
          className="haw-evo-time"
          dateTime={entry.created_at_ms > 0 ? new Date(entry.created_at_ms).toISOString() : undefined}
          title={formatEvoTime(entry.created_at_ms)}
        >
          {relativeEvoTime(entry.created_at_ms)}
        </time>
      </div>
      <p className="haw-evo-history-transition">
        <strong>{entry.previous_strategy_name || 'baseline'}</strong>
        <span aria-hidden="true"> → </span>
        <strong>{entry.strategy_name}</strong>
        {entry.generation ? <span className="haw-evo-version"> gen {entry.generation}</span> : null}
      </p>
      {entry.reason && <p className="haw-evo-history-reason">{entry.reason}</p>}
      <div className="haw-evo-history-meta">
        {entry.fitness_delta != null && Number.isFinite(entry.fitness_delta) && (
          <span>benchmark Δ {signedDelta(entry.fitness_delta)}</span>
        )}
        {entry.validated_episodes != null && (
          <span>{entry.validated_episodes} validated</span>
        )}
        {entry.benchmark_verdict && <span>benchmark {entry.benchmark_verdict}</span>}
        {entry.evidence_ids.length > 0 && (
          <span title={entry.evidence_ids.join('\n')}>{entry.evidence_ids.length} evidence</span>
        )}
      </div>
    </li>
  );
}

function StrategyRow({ strategy, active }: { strategy: EvoStrategy; active: boolean }) {
  const generation = strategy.generation ?? 1;
  return (
    <li className={`haw-evo-strategy haw-evo-strategy-row${active ? ' is-active' : ''}`}>
      <div className="haw-evo-strategy-head">
        <span className="haw-evo-strategy-name">
          <strong title={strategy.name}>{strategy.name}</strong>
          <span className="haw-evo-version">v{strategy.version} · gen {generation}</span>
        </span>
        <span className="haw-evo-chip" data-status={strategy.status}>
          {strategy.status}
        </span>
      </div>
      <div className="haw-evo-strategy-stats">
        <span className="haw-evo-stat">score {formatEvoScore(strategy.score)}</span>
        <span className="haw-evo-stat">trials {strategy.trials}</span>
        <span className="haw-evo-stat">wins {strategy.wins}</span>
      </div>
    </li>
  );
}

function routingValue(value?: string | null): string {
  return value?.trim() ? value.trim() : 'unset';
}

interface HarnessRow {
  label: string;
  value: string;
  on: boolean;
}

/**
 * Plain-language view of the levers the active strategy's genome hands to the
 * harness for the next run. This is the same policy the run loop derives, so
 * the panel explains behavior instead of making the person decode raw genome
 * fields.
 */
function harnessRows(strategy: EvoStrategy): HarnessRow[] {
  const genome = strategy.genome;
  if (!genome) return [];
  const rows: HarnessRow[] = [
    {
      label: 'Verify before finishing',
      value: strategy.verify_before_done ? 'on' : 'off',
      on: strategy.verify_before_done,
    },
    {
      label: 'Investigate before editing',
      value: strategy.investigate_first ? 'on' : 'off',
      on: strategy.investigate_first,
    },
    {
      label: 'Continuation nudges',
      value: `${strategy.max_continuation_nudges} before settling`,
      on: strategy.max_continuation_nudges > 0,
    },
    {
      label: 'Parallel reads',
      value: genome.execution?.parallel_tools === false ? 'one at a time' : 'up to 4',
      on: genome.execution?.parallel_tools !== false,
    },
    {
      label: 'Code mode',
      value: genome.execution?.code_mode ?? 'auto',
      on: (genome.execution?.code_mode ?? 'auto') !== 'off',
    },
    {
      label: 'Context budget',
      value: `${genome.context?.max_tokens ?? 24000} tokens`,
      on: true,
    },
    {
      label: 'Recovery retries',
      value: `${genome.recovery?.max_retries ?? 1} · ${genome.recovery?.strategy ?? 'repair-in-place'}`,
      on: true,
    },
    {
      label: 'Verification',
      value: `${genome.verification?.strategy ?? 'focused'}${
        genome.verification?.full_suite_fallback ? ' + full suite fallback' : ''
      }`,
      on: true,
    },
    {
      label: 'Planning',
      value: genome.planning?.strategy ?? 'inspect-then-edit',
      on: true,
    },
  ];
  return rows;
}

export function GenomeSummary({
  genome,
  previous,
}: {
  genome?: EvoGenome | null;
  previous?: EvoGenome | null;
}) {
  const rows = genomeRows(genome);
  if (rows.length === 0) return null;
  const previousRows = new Map(genomeRows(previous).map((row) => [row.label, row.value]));
  return (
    <div className="haw-evo-genome" aria-label="Agent genome">
      {previous && (
        <p className="haw-evo-genome-caption">Changed rows are highlighted against the previous strategy.</p>
      )}
      {rows.map((row) => {
        const before = previousRows.get(row.label);
        const changed = Boolean(previous && before !== undefined && before !== row.value);
        return (
          <div
            key={row.label}
            className={`haw-evo-genome-row${changed ? ' is-changed' : ''}`}
            data-changed={changed ? 'true' : undefined}
          >
            <span>{row.label}</span>
            <div className="haw-evo-genome-values">
              <code>{row.value}</code>
              {changed && before !== undefined && (
                <code className="haw-evo-genome-prev">was {before}</code>
              )}
            </div>
          </div>
        );
      })}
    </div>
  );
}

function BenchmarkSummary({ benchmark }: { benchmark: EvoBenchmarkSummary }) {
  return (
    <div className="haw-evo-benchmark" aria-label="Benchmark evaluation">
      <div className="haw-evo-benchmark-head">
        <span className="haw-evo-chip" data-status={benchmark.verdict}>
          {benchmark.verdict}
        </span>
        <span className="haw-evo-stat">
          benchmark {formatEvoScore(benchmark.baseline_fitness)} →{' '}
          {formatEvoScore(benchmark.candidate_fitness)}
        </span>
        <span className="haw-evo-stat">
          Δ {benchmark.fitness_delta >= 0 ? '+' : ''}
          {benchmark.fitness_delta.toFixed(3)}
        </span>
        <span className="haw-evo-stat">{benchmark.scenarios} scenarios</span>
      </div>
      {benchmark.message && <p className="haw-evo-benchmark-message">{benchmark.message}</p>}
      <p className="haw-evo-quiet">
        correctness {benchmark.correctness_pass ? 'pass' : 'fail'} · regression{' '}
        {benchmark.regression_pass ? 'pass' : 'fail'}
      </p>
    </div>
  );
}

function SkillRow({
  skill,
  sharing,
  onShare,
}: {
  skill: EvoSkill;
  sharing: boolean;
  onShare: (skill: EvoSkill) => void;
}) {
  const sourceCount = Array.isArray(skill.source_episode_ids) ? skill.source_episode_ids.length : 0;
  return (
    <li className="haw-evo-skill">
      <div className="haw-evo-skill-head">
        <strong>{skill.name}</strong>
        <span className="haw-evo-badge" data-ok={skill.validated}>
          {skill.validated ? 'validated' : 'draft'}
        </span>
        {skill.shared && <span className="haw-evo-badge" data-ok="true">shared</span>}
        <span className="haw-evo-stat">conf {formatEvoScore(skill.confidence)}</span>
        <span className="haw-evo-stat">sources {sourceCount}</span>
        <span className="haw-evo-stat">gen {skill.generation ?? 1}</span>
        <button
          type="button"
          className="haw-mini-btn"
          onClick={() => onShare(skill)}
          disabled={sharing || skill.shared}
          aria-label={`Share skill ${skill.name}`}
        >
          <PhosphorIcon icon={ShareNetworkIcon} size={12} strokeWidth={1.8} color="currentColor" />
          {sharing ? 'Sharing…' : skill.shared ? 'Shared' : 'Share'}
        </button>
      </div>
      {skill.description && <p className="haw-evo-skill-desc">{skill.description}</p>}
      {skill.content && <p className="haw-evo-skill-content">{skill.content}</p>}
    </li>
  );
}

function EpisodeRow({
  episode,
  correcting,
  onOpenThread,
  onMarkCorrected,
}: {
  episode: EvoEpisode;
  correcting: boolean;
  onOpenThread?: () => void;
  onMarkCorrected?: () => void;
}) {
  const outcome = (episode.outcome || 'unverified').replace(/_/g, ' ');
  const outcomeOk =
    episode.outcome === 'verified_success'
      ? true
      : episode.outcome && episode.outcome !== 'unverified'
        ? false
        : undefined;
  return (
    <li className="haw-evo-episode">
      <div className="haw-evo-episode-head">
        <strong title={episode.goal}>{episode.goal || 'Untitled goal'}</strong>
        <span className="haw-evo-episode-badges">
          <span className="haw-evo-badge" data-ok={episode.success}>
            {episode.success ? 'success' : 'failed'}
          </span>
          <span className="haw-evo-badge" data-ok={episode.verified}>
            {episode.verified ? 'verified' : 'unverified'}
          </span>
          {episode.outcome && episode.outcome !== 'unverified' && (
            <span className="haw-evo-badge" data-ok={outcomeOk} title={`Outcome: ${outcome}`}>
              {outcome}
            </span>
          )}
        </span>
        <time
          className="haw-evo-time"
          dateTime={episode.created_at_ms > 0 ? new Date(episode.created_at_ms).toISOString() : undefined}
          title={formatEvoTime(episode.created_at_ms)}
        >
          {formatEvoTime(episode.created_at_ms)}
        </time>
      </div>
      {episode.context && <p className="haw-evo-episode-context">{episode.context}</p>}
      <p className="haw-evo-episode-evidence">{episode.evidence || 'No evidence recorded.'}</p>
      {(onOpenThread || (onMarkCorrected && episode.outcome !== 'user_corrected')) && (
        <div className="haw-evo-episode-actions">
          {onOpenThread && (
            <button type="button" className="haw-mini-btn" onClick={onOpenThread}>
              Open thread
            </button>
          )}
          {onMarkCorrected && episode.outcome !== 'user_corrected' && (
            <button
              type="button"
              className="haw-mini-btn"
              disabled={correcting}
              onClick={onMarkCorrected}
              title="Record that a person corrected this run"
            >
              {correcting ? 'Marking…' : 'Mark corrected'}
            </button>
          )}
        </div>
      )}
    </li>
  );
}

export default function EvoPanel({
  open,
  onClose,
  dir,
  botId = null,
  focus = null,
  onOpenThread,
}: EvoPanelProps) {
  const scopeDir = (dir ?? '.').trim() || '.';
  const scopeBotId = (botId ?? '').trim() || null;
  const [status, setStatus] = useState<EvoStatus | null>(null);
  const [strategies, setStrategies] = useState<EvoStrategy[]>([]);
  const [episodes, setEpisodes] = useState<EvoEpisode[]>([]);
  const [history, setHistory] = useState<EvoHistoryEntry[]>([]);
  const [skills, setSkills] = useState<EvoSkill[]>([]);
  const [intelligence, setIntelligence] = useState<EvoIntelligence | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<BusyAction>(null);
  const [sharingId, setSharingId] = useState<string | null>(null);
  const [decidingId, setDecidingId] = useState<string | null>(null);
  const [correctingId, setCorrectingId] = useState<string | null>(null);
  const [confirmRollback, setConfirmRollback] = useState(false);
  const [outcomeFilter, setOutcomeFilter] = useState<
    'all' | 'verified_success' | 'false_completion' | 'user_corrected' | 'other'
  >('all');
  const [actionMessage, setActionMessage] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  const [controlling, setControlling] = useState(false);
  const evoRevision = useEvoStore((state) => state.revision);
  const historyRef = useRef<HTMLElement | null>(null);
  const intelligenceRef = useRef<HTMLElement | null>(null);
  const guidanceRef = useRef<HTMLDivElement | null>(null);
  const judged = intelligence?.judged_sessions ?? [];
  const minValidated = Math.max(1, status?.min_validated_episodes ?? 2);
  const remainingValidated = Math.max(0, minValidated - (status?.validated_episodes ?? 0));
  const rollbackTarget = status?.previous?.name || 'standard';
  const filteredEpisodes = useMemo(() => {
    if (outcomeFilter === 'all') return episodes;
    if (outcomeFilter === 'other') {
      return episodes.filter((episode) => {
        const outcome = episode.outcome ?? 'unverified';
        return !['verified_success', 'false_completion', 'user_corrected'].includes(outcome);
      });
    }
    return episodes.filter((episode) => (episode.outcome ?? 'unverified') === outcomeFilter);
  }, [episodes, outcomeFilter]);

  useEffect(() => {
    if (!open || loading || controlling || decidingId || !intelligence) return;
    let cancelled = false;
    let pending = false;
    const timer = window.setInterval(async () => {
      if (pending || document.hidden) return;
      pending = true;
      try {
        const next = await evoIntelligence(scopeDir);
        if (!cancelled && next.scope === intelligence.scope) setIntelligence(next);
      } catch (err) {
        if (!cancelled) setError(evoErrorText(err));
      } finally {
        pending = false;
      }
    }, 30000);
    return () => { cancelled = true; window.clearInterval(timer); };
  }, [open, loading, controlling, decidingId, scopeDir, intelligence]);

  useEffect(() => {
    setStatus(null);
    setStrategies([]);
    setEpisodes([]);
    setHistory([]);
    setSkills([]);
    setIntelligence(null);
    setActionMessage(null);
    setError(null);
    setConfirmRollback(false);
    setOutcomeFilter('all');
  }, [scopeDir, scopeBotId]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    const skillsPromise = evoSkills(scopeDir, scopeBotId).catch(() => [] as EvoSkill[]);
    const intelligencePromise = evoIntelligence(scopeDir).catch(() => null);
    const historyPromise = evoHistory(scopeDir, 30).catch(() => [] as EvoHistoryEntry[]);
    void Promise.all([
      evoStatus(scopeDir),
      evoStrategies(scopeDir),
      evoEpisodes(scopeDir, 25),
      historyPromise,
      skillsPromise,
      intelligencePromise,
    ])
      .then(([nextStatus, nextStrategies, nextEpisodes, nextHistory, nextSkills, nextIntelligence]) => {
        if (cancelled) return;
        setStatus(nextStatus);
        setStrategies(Array.isArray(nextStrategies) ? nextStrategies : []);
        setEpisodes(Array.isArray(nextEpisodes) ? nextEpisodes : []);
        setHistory(Array.isArray(nextHistory) ? nextHistory : []);
        setSkills(Array.isArray(nextSkills) ? nextSkills : []);
        setIntelligence(nextIntelligence ?? null);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(evoErrorText(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, scopeDir, scopeBotId, tick, evoRevision]);

  useEffect(() => {
    if (!open || loading) return;
    const target =
      focus === 'history'
        ? historyRef.current
        : focus === 'proposals'
          ? intelligenceRef.current
          : focus === 'guidance'
            ? guidanceRef.current
            : null;
    if (target && typeof target.scrollIntoView === 'function') {
      target.scrollIntoView({ block: 'start' });
    }
  }, [open, loading, focus, status]);

  const refresh = useCallback(() => {
    setTick((value) => value + 1);
  }, []);

  const runEvolve = useCallback(async () => {
    if (busy) return;
    setBusy('evolve');
    setError(null);
    setActionMessage(null);
    try {
      const report = await evoEvolve(scopeDir);
      setActionMessage(report?.message?.trim() || 'EVO run complete.');
      setTick((value) => value + 1);
    } catch (err) {
      setError(evoErrorText(err));
    } finally {
      setBusy(null);
    }
  }, [busy, scopeDir]);

  const runRollback = useCallback(async () => {
    if (busy) return;
    setBusy('rollback');
    setError(null);
    setActionMessage(null);
    setConfirmRollback(false);
    try {
      const restored = await evoRollback(scopeDir);
      setActionMessage(`Rolled back to ${restored?.name ?? 'standard'}.`);
      setTick((value) => value + 1);
    } catch (err) {
      setError(evoErrorText(err));
    } finally {
      setBusy(null);
    }
  }, [busy, scopeDir]);

  const runShareSkill = useCallback(
    async (skill: EvoSkill) => {
      if (sharingId) return;
      setSharingId(skill.id);
      setError(null);
      setActionMessage(null);
      try {
        const updated = await evoShareSkill(scopeDir, skill.id);
        setSkills((current) =>
          current.map((item) =>
            item.id === updated.id ? updated : item,
          ),
        );
        setActionMessage(`Shared skill ${updated?.name ?? skill.name}.`);
      } catch (err) {
        setError(evoErrorText(err));
      } finally {
        setSharingId(null);
      }
    },
    [scopeDir, sharingId],
  );

  const markCorrected = useCallback(
    async (episode: EvoEpisode) => {
      if (correctingId) return;
      setCorrectingId(episode.id);
      setError(null);
      setActionMessage(null);
      try {
        const updated = await evoRecordOutcome(
          scopeDir,
          episode.session_id,
          `user-corrected:${episode.id}`,
          'user_corrected',
          null,
          null,
          'Marked corrected in the EVO panel.',
        );
        if (updated) {
          setEpisodes((current) =>
            current.map((item) => (item.id === updated.id ? updated : item)),
          );
        }
        setActionMessage(`Marked '${episode.goal || episode.id}' as corrected.`);
        setTick((value) => value + 1);
      } catch (err) {
        setError(evoErrorText(err));
      } finally {
        setCorrectingId(null);
      }
    },
    [correctingId, scopeDir],
  );

  // A proposal decision records a review only: it never applies the change.
  const decideProposal = useCallback(
    async (proposal: EvoProposal, approve: boolean) => {
      if (decidingId) return;
      setDecidingId(proposal.id);
      setError(null);
      setActionMessage(null);
      try {
        const updated = await evoProposalDecide(proposal.id, approve);
        setIntelligence((current) =>
          current
            ? {
                ...current,
                proposals: current.proposals.map((item) =>
                  item.id === updated.id ? updated : item,
                ),
              }
            : current,
        );
        setActionMessage(`${approve ? 'Approved' : 'Rejected'}: ${updated.title}`);
      } catch (err) {
        setError(evoErrorText(err));
      } finally {
        setDecidingId(null);
      }
    },
    [decidingId],
  );

  useEffect(() => {
    if (!open) return;
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        onClose();
      }
    };
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.body.style.overflow = previousOverflow;
      document.removeEventListener('keydown', onKey, true);
    };
  }, [open, onClose]);

  const activeStrategy = status?.active ?? null;
  const policyRows = activeStrategy ? harnessRows(activeStrategy) : [];
  const promotedOnce = history.some((entry) => entry.verdict === 'promoted');
  const learningSteps = status
    ? [
        {
          title: 'Observe runs',
          detail: 'Every finished session becomes an episode.',
          state: status.total_episodes > 0 ? 'done' : 'current',
        },
        {
          title: 'Verify outcomes',
          detail: 'Checks mark a run verified, failed or corrected.',
          state: status.validated_episodes > 0 ? 'done' : 'current',
        },
        {
          title: 'Compare strategies',
          detail: 'Candidate instructions are measured against the active ones.',
          state:
            status.validated_episodes >= minValidated
              ? 'done'
              : status.validated_episodes > 0
                ? 'current'
                : 'upcoming',
        },
        {
          title: 'Promote only on evidence',
          detail: 'A clear win replaces the instructions sent to the model.',
          state: promotedOnce ? 'done' : 'upcoming',
        },
      ]
    : [];
  const heroTitle = !status
    ? ''
    : status.validated_episodes >= minValidated
      ? `${status.active.name} is ready for promotion review`
      : status.total_episodes === 0
        ? 'EVO is waiting for its first run'
        : `EVO needs ${remainingValidated} more verified run${remainingValidated === 1 ? '' : 's'}`;
  const heroText = !status
    ? ''
    : status.validated_episodes >= minValidated
      ? `EVO has enough validated evidence to evaluate the next strategy. The model keeps using ${status.active.name} until a candidate clears the promotion gate.`
      : status.total_episodes === 0
        ? 'EVO learns from completed runs. Finish a task and verify the result to start the loop.'
        : `EVO has watched ${status.total_episodes} run${status.total_episodes === 1 ? '' : 's'} in this scope, but only ${status.validated_episodes} had an independent verdict. It stays on the safe default until verified outcomes accumulate — the instructions sent to the model do not change without evidence.`;

  if (!open) return null;

  return (
    <div className="haw-evo-screen" role="dialog" aria-modal="true" aria-label="EVO strategy">
      <header className="haw-evo-topbar">
        <div className="haw-evo-topbar-left">
          <button type="button" className="haw-evo-back" onClick={onClose} aria-label="Back">
            <PhosphorIcon icon={ArrowLeftIcon} size={16} strokeWidth={1.8} color="currentColor" />
            <span>Back</span>
          </button>
          <div className="haw-evo-topbar-title">
            <strong>EVO</strong>
            <span>Learning strategy</span>
          </div>
        </div>
        <div className="haw-evo-scope" title={scopeDir}>
          <span>Scope</span>
          <code>{status?.scope ?? scopeDir}</code>
        </div>
        <div className="haw-evo-actions">
          <button
            type="button"
            className="haw-mini-btn"
            onClick={refresh}
            disabled={loading}
            aria-label="Refresh EVO status"
          >
            <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
            Refresh
          </button>
          <button
            type="button"
            className="haw-mini-btn haw-primary"
            onClick={() => void runEvolve()}
            disabled={busy !== null}
          >
            <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.8} color="currentColor" />
            {busy === 'evolve' ? 'Evolving…' : 'Run evolve'}
          </button>
          <button
            type="button"
            className="haw-mini-btn haw-danger"
            onClick={() => setConfirmRollback(true)}
            disabled={busy !== null}
            title={`Rollback to ${rollbackTarget}`}
          >
            <PhosphorIcon icon={ArrowUUpLeftIcon} size={12} strokeWidth={1.8} color="currentColor" />
            {busy === 'rollback' ? 'Rolling back…' : 'Rollback'}
          </button>
        </div>
      </header>

      <div className="haw-evo-scroll">
        <div className="haw-evo-page">
          {confirmRollback && status && (
            <div className="haw-evo-confirm" role="alertdialog" aria-label="Confirm rollback">
              <p>
                Rollback to <strong>{rollbackTarget}</strong>? <strong>{status.active.name}</strong>{' '}
                will be retired.
              </p>
              <div className="haw-evo-confirm-actions">
                <button
                  type="button"
                  className="haw-mini-btn haw-danger"
                  disabled={busy !== null}
                  onClick={() => void runRollback()}
                >
                  <PhosphorIcon icon={CheckIcon} size={12} strokeWidth={2} color="currentColor" />
                  Confirm rollback
                </button>
                <button
                  type="button"
                  className="haw-mini-btn"
                  disabled={busy !== null}
                  onClick={() => setConfirmRollback(false)}
                >
                  <PhosphorIcon icon={XIcon} size={12} strokeWidth={2} color="currentColor" />
                  Cancel
                </button>
              </div>
            </div>
          )}

          {actionMessage && (
            <p className="haw-evo-note" role="status">
              {actionMessage}
            </p>
          )}
          {error && (
            <div className="haw-evo-error" role="alert">
              <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="currentColor" />
              <span>{error}</span>
            </div>
          )}

          {loading && !status ? (
            <div className="haw-evo-empty" role="status">
              <PhosphorIcon icon={ActivityIcon} size={18} strokeWidth={1.6} color="currentColor" />
              <span>Loading EVO…</span>
            </div>
          ) : status ? (
            <>
              <section className="haw-evo-hero" aria-label="How EVO is doing">
                <div className="haw-evo-hero-main">
                  <span className="haw-evo-hero-kicker">How EVO is doing</span>
                  <h3 className="haw-evo-hero-title">{heroTitle}</h3>
                  <p className="haw-evo-hero-text">{heroText}</p>
                  <div className="haw-evo-hero-facts">
                    <span>
                      <strong>{status.total_episodes}</strong> episodes
                    </span>
                    <span>
                      <strong>{status.validated_episodes}</strong> validated
                    </span>
                    <span>
                      <strong>{history.length}</strong> strategy changes
                    </span>
                    <span>
                      model runs with <strong>{status.active.name}</strong>
                    </span>
                  </div>
                </div>
                <ol className="haw-evo-steps" aria-label="How EVO learns">
                  {learningSteps.map((step, index) => (
                    <li key={step.title} data-state={step.state}>
                      <span className="haw-evo-step-index" aria-hidden="true">
                        {index + 1}
                      </span>
                      <div>
                        <strong>{step.title}</strong>
                        <p>{step.detail}</p>
                      </div>
                    </li>
                  ))}
                </ol>
              </section>

              <div className="haw-evo-layout">
                <div className="haw-evo-main">
                  <section className="haw-evo-section" aria-label="Active strategy">
                    <div className="haw-evo-section-head">
                      <h3>Active strategy</h3>
                      <span className="haw-evo-chip" data-status={status.active.status}>
                        {status.active.status}
                      </span>
                    </div>
                    <div className="haw-evo-active">
                      <div className="haw-evo-active-title">
                        <strong>{status.active.name}</strong>
                        <span className="haw-evo-version">v{status.active.version}</span>
                        <span className="haw-evo-version">gen {status.active.generation ?? 1}</span>
                        <span className="haw-evo-chip">
                          {status.active.bot_id ? `bot ${status.active.bot_id}` : 'project scope'}
                        </span>
                      </div>
                      {status.active.description && (
                        <p className="haw-evo-desc">{status.active.description}</p>
                      )}
                      <div className="haw-evo-why">
                        <span className="haw-evo-why-label">Latest decision</span>
                        <p>
                          {history[0]?.reason ||
                            history[0]?.benchmark_message ||
                            status.last_report ||
                            'No strategy decision recorded yet. EVO evaluates candidates after validated episodes accumulate.'}
                        </p>
                        {history[0] && (
                          <span className="haw-evo-why-meta">
                            {verdictLabel(history[0].verdict)} · v{history[0].version} ·{' '}
                            {formatEvoTime(history[0].created_at_ms)}
                          </span>
                        )}
                      </div>
                      <dl className="haw-evo-metrics">
                        <div>
                          <dt>Score</dt>
                          <dd>{formatEvoScore(status.active.score)}</dd>
                        </div>
                        <div>
                          <dt>Trials</dt>
                          <dd>{status.active.trials}</dd>
                        </div>
                        <div>
                          <dt>Wins</dt>
                          <dd>{status.active.wins}</dd>
                        </div>
                        <div>
                          <dt>Episodes</dt>
                          <dd>
                            {status.validated_episodes} / {status.total_episodes}
                          </dd>
                        </div>
                      </dl>
                      <div className="haw-evo-progress" aria-label="Promotion progress">
                        <div className="haw-evo-progress-head">
                          <span>
                            {Math.min(status.validated_episodes, minValidated)} of {minValidated} validated episodes
                          </span>
                          <span>
                            {remainingValidated === 0
                              ? 'Ready for promotion review'
                              : `${remainingValidated} more needed to promote`}
                          </span>
                        </div>
                        <div className="haw-evo-progress-track" aria-hidden="true">
                          <span
                            style={{
                              width: `${Math.min(100, Math.round((status.validated_episodes / minValidated) * 100))}%`,
                            }}
                          />
                        </div>
                      </div>
                      {policyRows.length > 0 && (
                        <div className="haw-evo-policy" aria-label="What changes next run">
                          <div className="haw-evo-policy-head">
                            <strong>What changes next run</strong>
                            <span className="haw-evo-chip">dynamic harness</span>
                          </div>
                          <ul className="haw-evo-policy-list">
                            {policyRows.map((row) => (
                              <li key={row.label} data-on={row.on ? 'true' : undefined}>
                                <span className="haw-evo-policy-dot" aria-hidden="true" />
                                <span className="haw-evo-policy-label">{row.label}</span>
                                <code>{row.value}</code>
                              </li>
                            ))}
                          </ul>
                          <p className="haw-evo-quiet">
                            These levers come from the active genome and drive the harness directly
                            instead of hardcoded loop defaults.
                          </p>
                        </div>
                      )}
                      {(status.effective_guidance?.trim() || status.active.guidance?.trim()) && (
                        <div className="haw-evo-guidance" ref={guidanceRef}>
                          <div className="haw-evo-guidance-head">
                            <strong>Guidance sent to the model next run</strong>
                            <span className="haw-evo-chip">exact text</span>
                          </div>
                          <pre className="haw-evo-guidance-text">
                            {status.effective_guidance?.trim() || status.active.guidance?.trim()}
                          </pre>
                        </div>
                      )}
                      <GenomeSummary
                        genome={status.active.genome}
                        previous={status.previous?.genome}
                      />
                      {status.benchmark && <BenchmarkSummary benchmark={status.benchmark} />}
                      {status.last_report && (
                        <p className="haw-evo-report">{status.last_report}</p>
                      )}
                    </div>
                  </section>

                  <section
                    className={`haw-evo-section${focus === 'history' ? ' is-focused' : ''}`}
                    aria-label="Strategy history"
                    ref={historyRef}
                  >
                    <div className="haw-evo-section-head">
                      <h3>History</h3>
                      <span className="haw-evo-count">{history.length}</span>
                    </div>
                    {history.length === 0 ? (
                      <p className="haw-evo-quiet">
                        No strategy changes recorded yet. EVO records a row when it promotes, rejects or
                        rolls back a strategy.
                      </p>
                    ) : (
                      <ul className="haw-evo-history">
                        {history.map((entry, index) => (
                          <HistoryEntryRow
                            key={entry.id}
                            entry={entry}
                            highlighted={focus === 'history' && index === 0}
                          />
                        ))}
                      </ul>
                    )}
                  </section>

                  <section className="haw-evo-section" aria-label="Recent episodes">
                    <div className="haw-evo-section-head">
                      <h3>Recent episodes</h3>
                      <div className="haw-evo-episode-tools">
                        <select
                          className="haw-evo-select"
                          aria-label="Filter episodes by outcome"
                          value={outcomeFilter}
                          onChange={(event) =>
                            setOutcomeFilter(
                              event.target.value as
                                | 'all'
                                | 'verified_success'
                                | 'false_completion'
                                | 'user_corrected'
                                | 'other',
                            )
                          }
                        >
                          <option value="all">All outcomes</option>
                          <option value="verified_success">Verified success</option>
                          <option value="false_completion">False completion</option>
                          <option value="user_corrected">User corrected</option>
                          <option value="other">Other</option>
                        </select>
                        <span className="haw-evo-count">
                          {filteredEpisodes.length}
                          {outcomeFilter !== 'all' ? ` / ${episodes.length}` : ''}
                        </span>
                      </div>
                    </div>
                    {episodes.length === 0 ? (
                      <p className="haw-evo-quiet">
                        No episodes recorded for this scope yet. Complete a verified run to feed EVO.
                      </p>
                    ) : filteredEpisodes.length === 0 ? (
                      <p className="haw-evo-quiet">No episodes match this outcome filter.</p>
                    ) : (
                      <ul className="haw-evo-episodes">
                        {filteredEpisodes.map((episode) => (
                          <EpisodeRow
                            key={episode.id}
                            episode={episode}
                            correcting={correctingId === episode.id}
                            onOpenThread={
                              episode.thread_id && onOpenThread
                                ? () => onOpenThread(episode.thread_id as string, scopeDir)
                                : undefined
                            }
                            onMarkCorrected={() => void markCorrected(episode)}
                          />
                        ))}
                      </ul>
                    )}
                  </section>
                </div>

                <aside className="haw-evo-side">
                  <section className="haw-evo-section" aria-label="Strategies">
                    <div className="haw-evo-section-head">
                      <h3>Strategies</h3>
                      <span className="haw-evo-count">{strategies.length}</span>
                    </div>
                    {strategies.length === 0 ? (
                      <p className="haw-evo-quiet">No strategies recorded yet.</p>
                    ) : (
                      <ul className="haw-evo-list">
                        {strategies.map((strategy) => (
                          <StrategyRow
                            key={strategy.id}
                            strategy={strategy}
                            active={strategy.id === status.active.id}
                          />
                        ))}
                      </ul>
                    )}
                  </section>

                  {intelligence && (
                    <section
                      className={`haw-evo-section${focus === 'proposals' ? ' is-focused' : ''}`}
                      aria-label="Supervisor intelligence"
                      ref={intelligenceRef}
                    >
                      <div className="haw-evo-section-head">
                        <h3>Intelligence</h3>
                        {typeof intelligence.paused === 'boolean' && (
                          <button type="button" className="haw-mini-btn" disabled={controlling || loading}
                            onClick={async () => {
                              setControlling(true);
                              try {
                                await evoSupervisorControl(scopeDir, intelligence.paused ? 'resume' : 'pause');
                                refresh();
                              } catch (err) {
                                setError(evoErrorText(err));
                              } finally {
                                setControlling(false);
                              }
                            }}>
                            {intelligence.paused ? 'Resume supervisor' : 'Pause supervisor'}
                          </button>
                        )}
                        <span className="haw-evo-count">
                          {intelligence.pending_jobs} queued · {intelligence.experiments.length} experiments
                        </span>
                      </div>
                      <dl className="haw-evo-metrics">
                        <div>
                          <dt>Population</dt>
                          <dd>{intelligence.population.size}</dd>
                        </div>
                        <div>
                          <dt>Frontier</dt>
                          <dd>{intelligence.population.frontier.length}</dd>
                        </div>
                        <div>
                          <dt>Best success</dt>
                          <dd>{intelligence.population.best_success ?? '—'}</dd>
                        </div>
                        <div>
                          <dt>Spread</dt>
                          <dd>{intelligence.population.success_spread.toFixed(2)}</dd>
                        </div>
                        {intelligence.cache?.hit_rate != null && (
                          <div>
                            <dt>Prompt cache</dt>
                            <dd>{Math.round(intelligence.cache.hit_rate * 100)}%</dd>
                          </div>
                        )}
                        {intelligence.calibration?.complexity_accuracy != null && (
                          <div>
                            <dt>Complexity match</dt>
                            <dd>
                              {Math.round(intelligence.calibration.complexity_accuracy * 100)}%
                            </dd>
                          </div>
                        )}
                        {intelligence.calibration?.risk_hit_rate != null && (
                          <div>
                            <dt>Risk hit rate</dt>
                            <dd>{Math.round(intelligence.calibration.risk_hit_rate * 100)}%</dd>
                          </div>
                        )}
                      </dl>
                      {judged.length > 0 && (
                        <details>
                          <summary>
                            {judged.filter(row => row.outcome === 'verified_success').length}/{judged.length} verified ·{' '}
                            {judged.filter(row => row.outcome === 'false_completion').length} false completions
                          </summary>
                          <ul className="haw-evo-list">
                            {judged.map(row => (
                              <li key={row.session} className="haw-evo-strategy">
                                <span className="haw-evo-strategy-name" title={row.session}>
                                  {row.session.slice(0, 8)} · {row.outcome.replace(/_/g, ' ')}
                                </span>
                                <span className="haw-evo-stat">{(row.duration_ms / 1000).toFixed(1)}s · {row.tools} calls</span>
                              </li>
                            ))}
                          </ul>
                        </details>
                      )}
                      {intelligence.diagnostics.length > 0 && (
                        <ul className="haw-evo-list">
                          {intelligence.diagnostics.map((row) => (
                            <li key={row.cause} className="haw-evo-strategy">
                              <span className="haw-evo-strategy-name">
                                <strong>{row.cause}</strong>
                              </span>
                              <span className="haw-evo-stat">{row.count} episodes</span>
                            </li>
                          ))}
                        </ul>
                      )}
                      <p className="haw-evo-quiet">
                        Review only — approving or rejecting records a decision; nothing is applied
                        automatically.
                      </p>
                      {intelligence.proposals.filter((proposal) => proposal.status === 'pending').length > 0 ? (
                        <ul className="haw-evo-list">
                          {intelligence.proposals
                            .filter((proposal) => proposal.status === 'pending')
                            .map((proposal) => (
                              <li key={proposal.id} className="haw-evo-strategy">
                                <span className="haw-evo-strategy-name">
                                  <strong title={proposal.rationale}>{proposal.title}</strong>
                                  <span className="haw-evo-version">{proposal.kind}</span>
                                </span>
                                <span className="haw-evo-proposal-actions">
                                  <button
                                    type="button"
                                    className="haw-mini-btn haw-primary"
                                    disabled={decidingId !== null}
                                    title="Record approval (does not apply the proposal)"
                                    onClick={() => void decideProposal(proposal, true)}
                                  >
                                    Approve
                                  </button>
                                  <button
                                    type="button"
                                    className="haw-mini-btn"
                                    disabled={decidingId !== null}
                                    title="Record rejection (does not apply the proposal)"
                                    onClick={() => void decideProposal(proposal, false)}
                                  >
                                    Reject
                                  </button>
                                </span>
                              </li>
                            ))}
                        </ul>
                      ) : (
                        <p className="haw-evo-quiet">
                          No pending proposals. EVO proposes changes after failure clusters from
                          validated episodes.
                        </p>
                      )}
                    </section>
                  )}

                  <section className="haw-evo-section" aria-label="Skills">
                    <div className="haw-evo-section-head">
                      <h3>Skills</h3>
                      <span className="haw-evo-count">{skills.length}</span>
                    </div>
                    {skills.length === 0 ? (
                      <p className="haw-evo-quiet">No skills mined for this scope yet.</p>
                    ) : (
                      <ul className="haw-evo-skills">
                        {skills.map((skill) => (
                          <SkillRow
                            key={skill.id}
                            skill={skill}
                            sharing={sharingId === skill.id}
                            onShare={(item) => void runShareSkill(item)}
                          />
                        ))}
                      </ul>
                    )}
                  </section>

                  <EvoCloudSection episodes={episodes} strategies={strategies} />
                </aside>
              </div>
            </>
          ) : !error ? (
            <div className="haw-evo-empty" role="status">
              <PhosphorIcon icon={ActivityIcon} size={18} strokeWidth={1.6} color="currentColor" />
              <span>No EVO data yet.</span>
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}
