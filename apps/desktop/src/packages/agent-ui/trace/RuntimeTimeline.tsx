import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { Icon } from '@phosphor-icons/react';
import {
  ArrowClockwiseIcon,
  BookmarkSimpleIcon,
  BrainIcon,
  CaretRightIcon,
  CodeIcon,
  CubeIcon,
  EnvelopeSimpleIcon,
  EyeIcon,
  LightningIcon,
  PlugsConnectedIcon,
  PulseIcon,
  ShieldCheckIcon,
  StackIcon,
  UsersThreeIcon,
  WrenchIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { useSurfaceSwitch } from '../../../lib/surfaceContext';
import {
  mergeRuntimeBuckets,
  runtimeScopeKey,
  useRuntimeEventStore,
} from '../../../store/runtimeEventStore';
import { groupRuntimeEvents, runtimeEventCount } from '../events/group';
import type {
  RuntimeEventGroup,
  RuntimeEventView,
  RuntimeFamily,
  RecoverySummary,
  InstructionRevisionSummary,
} from '../events/types';
import QualityGateCard from './QualityGateCard';
import RuntimeJsonDetails from './RuntimeJsonDetails';
import { recoveryWaitUntil, runtimeRowText } from './runtimeLine';
import { buildRuntimeRows, classifyRuntimeEvent, type RuntimeDetailsRow, type RuntimePrimaryRow, type RuntimeTimelineRow } from './runtimeAttention';
import SystemNoticeLine from '../transcript/SystemNoticeLine';
import { useCountdownSeconds } from './useCountdown';
import { formatRuntimeTime, runtimeTimeTitle, shortRuntimeHash } from './runtimeFormat';
import './runtime-timeline.css';

const FAMILY_ICONS: Record<RuntimeFamily, Icon> = {
  ark: PulseIcon,
  quality: ShieldCheckIcon,
  memory: BrainIcon,
  skills: LightningIcon,
  recovery: ArrowClockwiseIcon,
  tools: WrenchIcon,
  other: StackIcon,
};

const NAMESPACE_ICONS: Record<string, Icon> = {
  agent: UsersThreeIcon,
  mailbox: EnvelopeSimpleIcon,
  vanta: EyeIcon,
  checkpoint: BookmarkSimpleIcon,
  gateway: PlugsConnectedIcon,
  core: CubeIcon,
  codemode: CodeIcon,
  context: StackIcon,
};

function iconFor(group: RuntimeEventGroup): Icon {
  const namespace = group.events[0]?.namespace ?? '';
  return NAMESPACE_ICONS[namespace] ?? FAMILY_ICONS[group.family];
}

function scopeLabel(event: RuntimeEventView): string {
  if (event.scope.run) return `run ${event.scope.run}`;
  if (event.scope.agent) return `agent ${event.scope.agent}`;
  if (event.scope.session) return `session ${event.scope.session}`;
  if (event.scope.thread) return `thread ${event.scope.thread}`;
  return '';
}

function shortId(value: string): string {
  return value.length > 16 ? value.slice(0, 14) : value;
}

/** Countdown of the next model attempt; exists only when a deadline did. */
function RetryCountdown({ waitUntil, attempt }: { waitUntil: number; attempt?: string }) {
  const seconds = useCountdownSeconds(waitUntil);
  const announcedAttempt = useRef(attempt ?? '');
  const announcedZero = useRef(false);
  const [announcement, setAnnouncement] = useState('');

  // Announce the attempt change once, not every tick.
  useEffect(() => {
    const next = attempt ?? '';
    if (announcedAttempt.current === next) return;
    announcedAttempt.current = next;
    announcedZero.current = false;
    setAnnouncement(next ? `Attempt ${next}` : 'Retrying');
  }, [attempt]);

  // Announce the zero transition once.
  useEffect(() => {
    if (seconds === null) {
      announcedZero.current = false;
      return;
    }
    if (seconds > 0 || announcedZero.current) return;
    announcedZero.current = true;
    setAnnouncement('Retrying now');
  }, [seconds]);

  if (seconds === null) return null;
  return (
    <>
      <span className="haru-runtime-wait" aria-hidden="true">
        {seconds <= 0 ? '· retrying now' : `· next in ${seconds}s`}
      </span>
      <span className="haru-sr-only" role="status" aria-live="polite">
        {announcement}
      </span>
    </>
  );
}

function InstructionRevisionDetail({ instruction }: { instruction: InstructionRevisionSummary }) {
  return (
    <div className="haru-runtime-meta">
      <span className="haru-runtime-meta-key">revision</span>
      <span className="haru-runtime-meta-value">{instruction.revision ?? 'not reported'}</span>
      <span className="haru-runtime-meta-key">hash</span>
      <span className="haru-runtime-meta-value" title={instruction.totalHash}>
        {shortRuntimeHash(instruction.totalHash) || 'not reported'}
      </span>
      {instruction.changed.map((change) => (
        <span key={change.source} className="haru-runtime-meta-item">
          {change.source}
          <code>{shortRuntimeHash(change.hash)}</code>
        </span>
      ))}
      {instruction.removed.map((source) => (
        <span key={source} className="haru-runtime-meta-item is-removed">
          removed {source}
        </span>
      ))}
    </div>
  );
}

function RecoveryDetail({ recovery }: { recovery: RecoverySummary }) {
  const attempt =
    recovery.attempt !== undefined
      ? `attempt ${recovery.attempt}${recovery.maxAttempts ? `/${recovery.maxAttempts}` : ''}`
      : '';
  return (
    <div className="haru-runtime-meta">
      <span className="haru-runtime-meta-key">phase</span>
      <span className="haru-runtime-meta-value">{recovery.phase}</span>
      {recovery.kind && (
        <>
          <span className="haru-runtime-meta-key">kind</span>
          <span className="haru-runtime-meta-value">{recovery.kind}</span>
        </>
      )}
      {attempt && <span className="haru-runtime-meta-item">{attempt}</span>}
      {recovery.operation && (
        <span className="haru-runtime-meta-item">operation {shortId(recovery.operation)}</span>
      )}
      {recovery.outcome && <span className="haru-runtime-meta-item">outcome {recovery.outcome}</span>}
      {recovery.detail && <span className="haru-runtime-meta-item">{recovery.detail}</span>}
    </div>
  );
}

/** Expanded event: the details the quiet row hides. */
function RuntimeEventRow({ event }: { event: RuntimeEventView }) {
  const time = formatRuntimeTime(event.ts);
  const scope = scopeLabel(event);
  return (
    <div className="haru-runtime-event" data-severity={event.severity}>
      <div className="haru-runtime-event-head">
        <span className="haru-runtime-event-kind">{event.kind}</span>
        {event.rawKind && (
          <span className="haru-runtime-event-source" title={`Normalised from ${event.rawKind}`}>
            from {event.rawKind}
          </span>
        )}
        {scope && <span className="haru-runtime-event-scope">{scope}</span>}
        {time && (
          <time className="haru-runtime-time" dateTime={runtimeTimeTitle(event.ts)}>
            {time}
          </time>
        )}
      </div>
      <div className="haru-runtime-event-summary">{event.summary}</div>
      {event.instruction && <InstructionRevisionDetail instruction={event.instruction} />}
      {event.recovery && <RecoveryDetail recovery={event.recovery} />}
      <RuntimeJsonDetails payload={event.payload} />
    </div>
  );
}

/**
 * One quiet line per event group: icon, short label, muted detail and a count
 * for repeats. Timestamp, scope and payload live behind the expansion (and in
 * the hover tooltip); ordinary lifecycle rows stay gray, while warnings and
 * errors keep their stronger tone through `data-severity`.
 */
function RuntimeGroupRow({ group }: { group: RuntimeEventGroup }) {
  const last = group.events[group.events.length - 1];
  const row = runtimeRowText(group);
  const IconComponent = iconFor(group);
  const waitUntil = last ? recoveryWaitUntil(last) : undefined;
  const time = formatRuntimeTime(group.lastTs);
  const tooltip = [row.summary, last?.summary, last ? scopeLabel(last) : '', time ? runtimeTimeTitle(group.lastTs) ?? time : '']
    .filter(Boolean)
    .join(' · ');
  return (
    <details className="haru-runtime-group" data-severity={group.severity} data-family={group.family}>
      <summary className="haru-runtime-row" title={tooltip || undefined}>
        <span className="haru-runtime-chevron" aria-hidden="true">
          <PhosphorIcon icon={CaretRightIcon} size={12} strokeWidth={2} color="currentColor" />
        </span>
        <span className="haru-runtime-icon" aria-hidden="true">
          <PhosphorIcon icon={IconComponent} size={13} strokeWidth={1.7} color="currentColor" />
        </span>
        <span className="haru-runtime-label">{row.label}</span>
        {row.summary && <span className="haru-runtime-summary">{row.summary}</span>}
        {waitUntil !== undefined && (
          <RetryCountdown
            waitUntil={waitUntil}
            attempt={last?.recovery?.attempt !== undefined ? String(last.recovery.attempt) : undefined}
          />
        )}
        {group.count > 1 && (
          <span className="haru-runtime-count" aria-label={`${group.count} events`}>
            {group.count}
          </span>
        )}
        <span className="haru-runtime-status" data-status={group.status}>
          {group.status}
        </span>
      </summary>
      <div className="haru-runtime-details">
        {group.events.map((event) => (
          <RuntimeEventRow key={event.id} event={event} />
        ))}
      </div>
    </details>
  );
}

/**
 * A primary line: the three or four words an end user needs, on one quiet
 * borderless row. Errors keep their row, print the readable reason and show
 * their event detail expanded; nothing about them is behind a toggle.
 */
function RuntimePrimaryLine({ row }: { row: RuntimePrimaryRow }) {
  const lastGroup = row.groups[row.groups.length - 1];
  const last = lastGroup?.events[lastGroup.events.length - 1];
  const title = last ? [last.summary, runtimeTimeTitle(last.ts)].filter(Boolean).join(' · ') : undefined;
  return (
    <div
      className="haru-runtime-primary"
      data-severity={row.severity}
      data-error={row.error || undefined}
      title={title || undefined}
    >
      <div className="haru-runtime-primary-line">
        <span className="haru-runtime-primary-label">
          {row.label}
          {row.count > 1 ? ` ×${row.count}` : ''}
        </span>
        {!row.error && row.detail && (
          <span className="haru-runtime-primary-detail">{row.detail}</span>
        )}
      </div>
      {row.error && (
        <>
          <div className="haru-runtime-primary-reason">
            {row.detail || 'The run stopped with an error.'}
          </div>
          <div className="haru-runtime-error-detail">
            {row.groups
              .flatMap((group) => group.events)
              .map((event) => (
                <RuntimeEventRow key={event.id} event={event} />
              ))}
          </div>
        </>
      )}
    </div>
  );
}

/**
 * One minimal toggle for every internal event. Collapsed by default (local
 * state, not persisted); expanding shows the existing full group rows.
 */
function RuntimeInternalRow({ row, hiddenEvents = 0 }: { row: RuntimeDetailsRow; hiddenEvents?: number }) {
  const [open, setOpen] = useState(false);
  const panelId = useId();
  return (
    <div className="haru-runtime-internal">
      <button
        type="button"
        className="haru-runtime-row haru-runtime-internal-toggle"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={() => setOpen((value) => !value)}
      >
        <span className="haru-runtime-chevron" aria-hidden="true">
          <PhosphorIcon icon={CaretRightIcon} size={12} strokeWidth={2} color="currentColor" />
        </span>
        <span className="haru-runtime-internal-label">Details · {row.count}</span>
      </button>
      {open && (
        <div
          id={panelId}
          className="haru-runtime-details haru-runtime-internal-panel"
          role="group"
          aria-label="Internal runtime events"
        >
          {hiddenEvents > 0 && (
            <div className="haru-runtime-more" role="note">
              {hiddenEvents} earlier event{hiddenEvents === 1 ? '' : 's'} hidden
            </div>
          )}
          {row.groups.map((group) => (
            <RuntimeGroupRow key={group.key} group={group} />
          ))}
        </div>
      )}
    </div>
  );
}

function RuntimeRow({ row, onOpenQuality }: { row: RuntimeTimelineRow; onOpenQuality?: () => void }) {
  if (row.kind === 'details') return <RuntimeInternalRow row={row} />;
  if (row.groups.length === 1 && row.groups[0].kind === 'quality.gate.completed') {
    const cards = row.groups[0].events.filter((event) => event.quality);
    if (cards.length > 0) {
      return (
        <>
          {cards.map((event) => (
            <QualityGateCard key={event.id} event={event} onOpenQuality={onOpenQuality} />
          ))}
        </>
      );
    }
  }
  return <RuntimePrimaryLine row={row} />;
}

export interface RuntimeTimelineProps {
  project?: string | null;
  threadId?: string | null;
  /**
   * Hosted surface this instance belongs to. When the other surface is active
   * the selectors return a constant, so hidden instances do not re-render on
   * every runtime event.
   */
  surface?: 'agent' | 'ide';
  className?: string;
  /** Newest groups rendered; older groups stay in the store. */
  renderCap?: number;
  /** Opens the Quality review tab, when the host surface can navigate there. */
  onOpenQuality?: () => void;
}

/**
 * Shared runtime event timeline, used by both the ADE conversation and the IDE
 * canonical transcript.
 *
 * Ultra-minimal by default: only errors render as primary lines; memory
 * writes, run lifecycle, recovery and every other internal event fold behind
 * one collapsed `Details · N` row. With no error there is nothing to show, so
 * the whole timeline renders nothing and the live activity row speaks for the
 * run instead.
 */
export function useRuntimeEvents({ project, threadId, surface }: RuntimeTimelineProps) {
  const surfaceSwitch = useSurfaceSwitch();
  const surfaceActive = !surfaceSwitch || !surface || surfaceSwitch.surface === surface;
  const threadKey = threadId ? runtimeScopeKey(project, threadId) : null;
  const threadBucket = useRuntimeEventStore((state) =>
    surfaceActive && threadKey ? state.buckets[threadKey] : undefined,
  );
  const projectBucket = useRuntimeEventStore((state) =>
    surfaceActive ? state.buckets[runtimeScopeKey(project, '*')] : undefined,
  );
  return useMemo(
    () => mergeRuntimeBuckets(threadBucket, projectBucket),
    [threadBucket, projectBucket],
  );
}

export function chatNotices(events: readonly RuntimeEventView[], timestamps: number[]) {
  const slots = new Map<number, Map<string, { id: string; title: string; tasks: Set<string>; reason: string; count: number }>>();
  const millis = (ts: number) => ts > 1e12 ? ts : ts * 1000;
  for (const event of events) {
    const view = classifyRuntimeEvent(event);
    if (!view.error && event.kind !== 'agent.retired') continue;
    const payload = event.payload;
    const goal = payload && typeof payload === 'object' && !Array.isArray(payload)
      ? payload.goal ?? payload.description : undefined;
    const text = typeof goal === 'string' ? goal.trim().split('\n')[0] : '';
    const file = text.match(/(?:^|[\\/\s])([\w.-]+\.[a-z0-9]{1,10})\b/i)?.[1];
    const task = file || text.split(/(?:\s+\(|\.\s|:\s)/)[0].slice(0, 60);
    const reason = view.detail.includes('kept hitting its output token limit')
      ? 'Output limit reached before the agent could finish.' : view.detail;
    const title = view.error ? view.label : 'Agent retired';
    const next = event.ts ? timestamps.findIndex((ts) => millis(ts) > millis(event.ts)) : -1;
    const slot = next < 0 ? timestamps.length : next;
    let notices = slots.get(slot);
    if (!notices) {
      notices = new Map();
      slots.set(slot, notices);
    }
    const key = JSON.stringify([title, reason]);
    const notice = notices.get(key) ?? { id: event.id, title, reason, tasks: new Set<string>(), count: 0 };
    if (task) notice.tasks.add(task);
    notice.count++;
    notices.set(key, notice);
  }
  return (index: number) => Array.from(slots.get(index)?.values() ?? [], (notice) => {
    const tasks = [...notice.tasks];
    const subject = tasks.slice(0, 3).join(', ') + (tasks.length > 3 ? ` +${tasks.length - 3} more` : '');
    const label = notice.count > 1 ? `${notice.title} ×${notice.count}` : notice.title;
    return <div className="haw-worker-outcome" key={notice.id}>
      <SystemNoticeLine title={label} detail={[subject, notice.reason].filter(Boolean).join(' · ')} compact />
    </div>;
  });
}

export default function RuntimeTimeline({
  project, threadId, surface, className, renderCap = 120, onOpenQuality,
}: RuntimeTimelineProps) {
  const events = useRuntimeEvents({ project, threadId, surface });
  const groups = useMemo(() => groupRuntimeEvents(events), [events]);
  const rows = useMemo(() => buildRuntimeRows(groups), [groups]);
  const primaryRows = rows.filter((row): row is RuntimePrimaryRow => row.kind === 'primary');
  const details = rows.find((row): row is RuntimeDetailsRow => row.kind === 'details');
  // The details body is collapsed by default; cap what it would render so a
  // long-lived ring cannot expand into hundreds of rows at once.
  const cappedDetails = useMemo(() => {
    if (!details || details.groups.length <= renderCap) return { row: details, hidden: 0 };
    const kept = details.groups.slice(details.groups.length - renderCap);
    return {
      row: { ...details, groups: kept },
      hidden: details.count - runtimeEventCount(kept),
    };
  }, [details, renderCap]);

  if (events.length === 0) return null;
  if (surface === 'agent') return <>{chatNotices(events, [])(0)}</>;
  // Errors are the only primary rows: nothing primary means nothing to show,
  // whether the thread is idle or a live activity row is already on screen.
  if (primaryRows.length === 0) return null;

  return (
    <section
      className={`haru-runtime${className ? ` ${className}` : ''}`}
      aria-label="Runtime events"
    >
      <div className="haru-runtime-list" role="list">
        {primaryRows.map((row) => (
          <div key={row.key} role="listitem">
            <RuntimeRow row={row} onOpenQuality={onOpenQuality} />
          </div>
        ))}
        {cappedDetails.row && (
          <div key={cappedDetails.row.key} role="listitem">
            <RuntimeInternalRow row={cappedDetails.row} hiddenEvents={cappedDetails.hidden} />
          </div>
        )}
      </div>
    </section>
  );
}
