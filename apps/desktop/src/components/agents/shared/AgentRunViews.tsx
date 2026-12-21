// Agent-run + pipeline visuals shared by every Orbit surface: the centre-tab
// console (`components/agents/AgentPanel.tsx`) and the standalone agent window
// (`agent-window/canvas/ConversationView.tsx`). Single source of truth - both
// surfaces import from here, nothing is duplicated per-host.
import { useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  StackIcon as Layers01Icon,
  XIcon as Cancel01Icon,
  CheckIcon as Tick01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  StopCircleIcon,
  WarningCircleIcon,
  FolderIcon as Folder01Icon,
} from '@phosphor-icons/react';
import { useAgentRunStore, type AgentRun, type DagRecord } from '../../../store/agentRunStore';
import { useStore } from '../../../store';
import { FONTS } from '../../agentic/constants';
import ProgressDots from '../../agentic/ProgressDots';

/**
 * Agent kinds are distinguished by oklch hue interpolation off --accent plus
 * the semantic status tokens, rather than seven hardcoded hexes, so a theme
 * switch (or a custom theme) re-tints the whole palette automatically.
 */
const KIND_COLORS: Record<string, string> = {
  research: 'color-mix(in oklch, var(--accent) 40%, var(--info))',
  plan: 'var(--accent)',
  edit: 'color-mix(in oklch, var(--accent) 30%, var(--error))',
  create: 'var(--success)',
  verify: 'color-mix(in oklch, var(--accent) 30%, var(--warning))',
  read: 'color-mix(in oklch, var(--accent) 50%, var(--info))',
  knowledge: 'color-mix(in oklch, var(--accent) 30%, var(--success))',
};

function statusColor(status: string): string {
  if (status === 'running' || status === 'retrying') return 'var(--accent)';
  if (status === 'completed') return 'var(--success)';
  if (status === 'failed' || status === 'cancelled') return 'var(--error)';
  return 'var(--text-dim)';
}

function fmtTime(ms: number): string {
  if (ms <= 0) return '—';
  if (ms < 1000) return `${ms}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  return `${Math.floor(s / 60)}m ${Math.round(s % 60)}s`;
}

/**
 * Compact wall-clock form for anything still in flight ("4s", "1m 12s").
 * Distinct from `fmtTime`, which renders a finished backend-reported duration.
 */
export function fmtElapsed(ms: number): string {
  if (ms < 0) return '0s';
  const s = Math.floor(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

export function isActiveRun(status: string): boolean {
  return status === 'running' || status === 'pending' || status === 'retrying';
}

export function isActiveDag(status: string): boolean {
  return status === 'running' || status === 'pending';
}

/** User-facing name for a durable last-known state ("pending" is "queued"). */
function lastKnownLabel(status: string): string {
  return status === 'pending' ? 'queued' : status === 'retrying' ? 'retrying' : status;
}

export function StatusDot({ status }: { status: string }) {
  const color = statusColor(status);
  if (status === 'running' || status === 'retrying') {
    return (
      <motion.span
        animate={{ opacity: [1, 0.2, 1] }}
        transition={{ duration: 1.2, repeat: Infinity }}
        style={{ width: 7, height: 7, borderRadius: '50%', background: color, boxShadow: `0 0 6px ${color}66`, flexShrink: 0 }}
      />
    );
  }
  return <span style={{ width: 7, height: 7, borderRadius: '50%', background: color, flexShrink: 0 }} />;
}

export function KindBadge({ kind }: { kind: string }) {
  const color = KIND_COLORS[kind] ?? 'var(--text-muted)';
  return (
    <span style={{
      fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, color,
      background: `color-mix(in srgb, ${color} 10%, transparent)`,
      border: `1px solid color-mix(in srgb, ${color} 20%, transparent)`,
      borderRadius: 4, padding: '1px 5px', flexShrink: 0,
    }}>
      {kind}
    </span>
  );
}

export function RunRow({ run, selected, onSelect, elapsed, progressDots, live = true, staleAge }: {
  run: AgentRun;
  selected: boolean;
  onSelect: () => void;
  /** Live wall-clock for in-flight runs; falls back to the reported duration. */
  elapsed?: number;
  progressDots?: boolean;
  /**
   * False for a durable row that says it was running but has no live event
   * behind it. Such a row keeps its honest last-known state and never pulses.
   */
  live?: boolean;
  /** "5d ago" for an unconfirmed durable row, instead of a fake live clock. */
  staleAge?: string;
}) {
  const active = isActiveRun(run.status);
  const confirmedLive = active && live;
  return (
    <button
      onClick={onSelect}
      style={{
        width: '100%', display: 'flex', alignItems: 'center', gap: 8, textAlign: 'left', cursor: 'pointer',
        padding: '7px 10px', borderRadius: 8, border: `1px solid ${selected ? 'var(--border-strong)' : 'transparent'}`,
        background: selected ? 'var(--bg-card)' : 'transparent', transition: 'background 0.12s',
      }}
      onMouseEnter={(e) => { if (!selected) e.currentTarget.style.background = 'var(--bg-hover)'; }}
      onMouseLeave={(e) => { if (!selected) e.currentTarget.style.background = 'transparent'; }}
    >
      {confirmedLive && progressDots
        ? <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
        : <StatusDot status={active && !confirmedLive ? 'unknown' : run.status} />}
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontFamily: FONTS.sans }}>
          {run.goal || run.id.slice(0, 20)}
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 2 }}>
          <KindBadge kind={run.kind} />
          <span className="haru-run-project" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontFamily: FONTS.mono }}>
            {run.dir ? run.projectName : 'scope unknown'}
          </span>
          {active && !confirmedLive && staleAge && (
            <span className="haru-run-stale" title="Last durable state was running; no live harness session is attached">
              <PhosphorIcon icon={WarningCircleIcon} size={10} strokeWidth={1.6} color="currentColor" />
              last known {lastKnownLabel(run.status)} · {staleAge}
            </span>
          )}
          {run.error && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {run.error}
            </span>
          )}
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 'auto', flexShrink: 0 }}>
            {run.turnsUsed > 0 ? `${run.turnsUsed}t · ` : ''}
            {confirmedLive && elapsed !== undefined ? fmtElapsed(elapsed) : fmtTime(run.timeMs)}
          </span>
        </div>
      </div>
    </button>
  );
}

export function DagRow({ dag, selected, onSelect, elapsed, progressDots }: {
  dag: DagRecord;
  selected: boolean;
  onSelect: () => void;
  /** Live wall-clock for in-flight pipelines; falls back to task progress. */
  elapsed?: number;
  progressDots?: boolean;
}) {
  const active = isActiveDag(dag.status);
  const done = Object.values(dag.tasks).filter((t) => t.status === 'completed' || t.status === 'failed').length;
  return (
    <button
      onClick={onSelect}
      style={{
        width: '100%', display: 'flex', alignItems: 'center', gap: 8, textAlign: 'left', cursor: 'pointer',
        padding: '7px 10px', borderRadius: 8, border: `1px solid ${selected ? 'var(--border-strong)' : 'transparent'}`,
        background: selected ? 'var(--bg-card)' : 'transparent',
      }}
      onMouseEnter={(e) => { if (!selected) e.currentTarget.style.background = 'var(--bg-hover)'; }}
      onMouseLeave={(e) => { if (!selected) e.currentTarget.style.background = 'transparent'; }}
    >
      {active && progressDots
        ? <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
        : <StatusDot status={dag.status} />}
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', display: 'flex', alignItems: 'center', gap: 5 }}>
          <PhosphorIcon icon={Layers01Icon} size={11} strokeWidth={1.5} color="var(--accent)" style={{ flexShrink: 0 }} />
          {dag.goal}
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, marginTop: 2 }}>
          <span className="haru-run-project" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
            {dag.dir ? dag.projectName : 'scope unknown'}
          </span>
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, color: 'var(--accent)' }}>pipeline</span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>
            {dag.taskCount > 0 ? `${done}/${dag.taskCount} · stage ${dag.stage + 1}` : 'starting…'}
          </span>
          {dag.error && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {dag.error}
            </span>
          )}
          {active && elapsed !== undefined && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 'auto', flexShrink: 0 }}>
              {fmtElapsed(elapsed)}
            </span>
          )}
        </div>
      </div>
      <div style={{ width: 64, height: 3, borderRadius: 2, background: 'var(--bg-hover)', overflow: 'hidden', flexShrink: 0 }}>
        <div style={{ width: `${dag.taskCount ? (done / dag.taskCount) * 100 : 0}%`, height: '100%', background: 'var(--accent)', transition: 'width 0.3s' }} />
      </div>
    </button>
  );
}

export function RunDetail({ run, onClose, onAbort, onFocus, elapsed, live = true }: {
  run: AgentRun;
  onClose: () => void;
  /** Abort the harness session that owns this run (main-window console only). */
  onAbort?: () => void;
  /** Jump to the project/file this run is working on (main-window console only). */
  onFocus?: () => void;
  /** Live wall-clock while the run is in flight. */
  elapsed?: number;
  /** False for a durable "running" row with no live harness session behind it. */
  live?: boolean;
}) {
  const retryRun = useAgentRunStore((s) => s.retryRun);
  const commitMemory = useAgentRunStore((s) => s.commitMemory);
  const [committed, setCommitted] = useState(false);
  const confirmedLive = isActiveRun(run.status) && live;

  const openFile = (path: string) => {
    void useStore.getState().openFile(path);
    window.dispatchEvent(new CustomEvent('haru:open-file-tree'));
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '10px 14px', borderBottom: '1px solid var(--border)', flexShrink: 0 }}>
        <StatusDot status={isActiveRun(run.status) && !confirmedLive ? 'unknown' : run.status} />
        <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)', fontWeight: 600, fontFamily: FONTS.sans, flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {run.goal || run.id}
        </span>
        <button onClick={onClose} title="Close" style={{ background: 'transparent', border: 'none', color: 'var(--text-dim)', cursor: 'pointer', fontSize: 'var(--font-sm)', padding: 2, display: 'flex' }}>
          <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} color="currentColor" />
        </button>
      </div>

      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '8px 14px', borderBottom: '1px solid var(--border)', flexShrink: 0, flexWrap: 'wrap' }}>
        <KindBadge kind={run.kind} />
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>{run.dir ? run.projectName : 'scope unknown'}</span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>turns {run.turnsUsed}</span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>
          {confirmedLive && elapsed !== undefined ? fmtElapsed(elapsed) : fmtTime(run.timeMs)}
        </span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0 }}>
          {run.id}
        </span>
        {run.currentTool && (
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--accent)', fontFamily: FONTS.mono, background: 'color-mix(in srgb, var(--accent) 10%, transparent)', padding: '2px 8px', borderRadius: 999 }}>
            {run.currentTool}
          </span>
        )}
        {run.currentFile && (
          <button
            onClick={() => openFile(run.currentFile as string)}
            title={`Open ${run.currentFile}`}
            style={{ display: 'flex', alignItems: 'center', gap: 4, background: 'transparent', border: 'none', cursor: 'pointer', padding: 0, fontSize: 'var(--font-3xs)', color: 'var(--accent)', fontFamily: FONTS.mono }}
          >
            <PhosphorIcon icon={ArrowRight01Icon} size={10} strokeWidth={1.75} color="currentColor" style={{ flexShrink: 0 }} />
            <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: 220 }}>{run.currentFile}</span>
          </button>
        )}
      </div>

      <div style={{ flex: 1, overflowY: 'auto', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 12, minHeight: 0 }}>
        {confirmedLive && (
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 'var(--font-2xs)', color: 'var(--text-muted)' }}>
            <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)' }} />
            Agent working…
          </div>
        )}

        {isActiveRun(run.status) && !confirmedLive && (
          <div className="haru-agent-stale-note" role="status">
            <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.6} color="currentColor" />
            <span>
              The harness has no live session for this run. Its last durable state was
              {` ${lastKnownLabel(run.status)}`}, so it is shown as unconfirmed and cannot
              be aborted from here.
            </span>
          </div>
        )}

        {run.error && (
          <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--error)', fontFamily: FONTS.mono, lineHeight: 1.5, background: 'color-mix(in srgb, var(--error) 8%, transparent)', border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)', borderRadius: 8, padding: '8px 10px', wordBreak: 'break-word' }}>
            {run.error}
          </div>
        )}

        {run.summary && (
          <div>
            <div style={{ fontSize: 'var(--font-3xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-dim)', marginBottom: 4 }}>Summary</div>
            <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.55, fontFamily: FONTS.sans }}>{run.summary}</div>
          </div>
        )}

        {run.findings && run.findings.length > 0 && (
          <div>
            <div style={{ fontSize: 'var(--font-3xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-dim)', marginBottom: 4 }}>Findings</div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              {run.findings.map((f, i) => (
                <div key={i} style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', lineHeight: 1.45, display: 'flex', gap: 6 }}>
                  <span style={{ color: 'var(--accent)', flexShrink: 0 }}>•</span>
                  <span>{f.description}{f.file ? <span style={{ color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 6 }}>{f.file}</span> : null}</span>
                </div>
              ))}
            </div>
          </div>
        )}

        {run.modifiedFiles && run.modifiedFiles.length > 0 && (
          <div>
            <div style={{ fontSize: 'var(--font-3xs)', textTransform: 'uppercase', letterSpacing: '0.08em', color: 'var(--text-dim)', marginBottom: 4 }}>Files changed</div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              {run.modifiedFiles.map((f, i) => (
                <button
                  key={i}
                  onClick={() => openFile(f)}
                  style={{ display: 'flex', alignItems: 'center', gap: 6, textAlign: 'left', background: 'transparent', border: 'none', cursor: 'pointer', padding: '2px 0', fontSize: 'var(--font-xs)', color: 'var(--accent)', fontFamily: FONTS.mono }}
                >
                  <PhosphorIcon icon={ArrowRight01Icon} size={11} strokeWidth={1.75} color="currentColor" style={{ flexShrink: 0 }} />
                  <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{f}</span>
                </button>
              ))}
            </div>
          </div>
        )}

        {run.status === 'completed' && !run.summary && !run.findings && (
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 'var(--font-2xs)', color: 'var(--success)' }}>
            <PhosphorIcon icon={Tick01Icon} size={12} strokeWidth={2} color="currentColor" />
            Completed
          </div>
        )}
      </div>

      <div style={{ display: 'flex', gap: 6, padding: '10px 14px', borderTop: '1px solid var(--border)', flexShrink: 0, flexWrap: 'wrap' }}>
        {onFocus && (
          <button
            onClick={onFocus}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, padding: '5px 12px', borderRadius: 6, background: 'var(--bg-card)', border: '1px solid var(--border-strong)', color: 'var(--text-main)', cursor: 'pointer' }}
          >
            <PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.6} color="currentColor" />
            Focus run
          </button>
        )}
        {onAbort && confirmedLive && (
          <button
            onClick={onAbort}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, padding: '5px 12px', borderRadius: 6, background: 'transparent', border: '1px solid color-mix(in srgb, var(--error) 40%, transparent)', color: 'var(--error)', cursor: 'pointer' }}
          >
            <PhosphorIcon icon={StopCircleIcon} size={11} strokeWidth={1.6} color="currentColor" />
            Abort
          </button>
        )}
        {(run.status === 'failed' || run.status === 'completed') && (
          <button
            onClick={() => void retryRun(run)}
            style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, padding: '5px 12px', borderRadius: 6, background: 'var(--bg-card)', border: '1px solid var(--border-strong)', color: 'var(--text-main)', cursor: 'pointer' }}
          >
            Retry
          </button>
        )}
        {(run.status === 'completed') && (
          <button
            onClick={() => { void commitMemory(run); setCommitted(true); }}
            style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, padding: '5px 12px', borderRadius: 6, background: 'var(--bg-card)', border: '1px solid var(--border-strong)', color: committed ? 'var(--success)' : 'var(--text-main)', cursor: 'pointer' }}
          >
            {committed && <PhosphorIcon icon={Tick01Icon} size={11} strokeWidth={2} color="currentColor" />}
            {committed ? 'Committed' : 'Commit to memory'}
          </button>
        )}
      </div>
    </div>
  );
}

export function DagDetail({ dag, onClose, elapsed }: { dag: DagRecord; onClose: () => void; elapsed?: number }) {
  const cancelDag = useAgentRunStore((s) => s.cancelDag);
  const entries = Object.entries(dag.tasks);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '10px 14px', borderBottom: '1px solid var(--border)', flexShrink: 0 }}>
        <StatusDot status={dag.status} />
        <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)', fontWeight: 600, fontFamily: FONTS.sans, flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', display: 'flex', alignItems: 'center', gap: 6 }}>
          <PhosphorIcon icon={Layers01Icon} size={13} strokeWidth={1.5} color="var(--accent)" style={{ flexShrink: 0 }} />
          {dag.goal}
        </span>
        <button onClick={onClose} title="Close" style={{ background: 'transparent', border: 'none', color: 'var(--text-dim)', cursor: 'pointer', fontSize: 'var(--font-sm)', padding: 2, display: 'flex' }}>
          <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} color="currentColor" />
        </button>
      </div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '8px 14px', borderBottom: '1px solid var(--border)', flexShrink: 0, flexWrap: 'wrap' }}>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>{dag.dir ? dag.projectName : 'scope unknown'}</span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>{dag.taskCount} tasks</span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>stage {dag.stage + 1}</span>
        {isActiveDag(dag.status) && elapsed !== undefined && (
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', fontFamily: FONTS.mono }}>{fmtElapsed(elapsed)}</span>
        )}
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0 }}>
          {dag.dagId}
        </span>
      </div>
      <div style={{ flex: 1, overflowY: 'auto', padding: '12px 14px', display: 'flex', flexDirection: 'column', gap: 6, minHeight: 0 }}>
        {dag.error && <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--error)', fontFamily: FONTS.mono }}>{dag.error}</div>}
        {entries.length === 0 && <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>Pipeline starting - tasks will appear as they launch…</div>}
        {entries.map(([id, t]) => (
          <div key={id} style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '7px 10px', borderRadius: 8, border: '1px solid var(--border)', background: 'var(--bg-surface)' }}>
            <StatusDot status={t.status} />
            <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', fontFamily: FONTS.mono, flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{id}</span>
            {t.error && <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)', fontFamily: FONTS.mono }}>{t.error.slice(0, 30)}</span>}
          </div>
        ))}
      </div>
      <div style={{ display: 'flex', gap: 6, padding: '10px 14px', borderTop: '1px solid var(--border)', flexShrink: 0 }}>
        {(dag.status === 'running' || dag.status === 'pending') && (
          <button
            onClick={() => void cancelDag(dag.dagId)}
            style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, padding: '5px 12px', borderRadius: 6, background: 'transparent', border: '1px solid color-mix(in srgb, var(--error) 40%, transparent)', color: 'var(--error)', cursor: 'pointer' }}
          >
            Cancel pipeline
          </button>
        )}
      </div>
    </div>
  );
}

export type RunFilter = 'all' | 'running' | 'done' | 'failed';

export interface GroupedRuns {
  running: AgentRun[];
  done: AgentRun[];
  failed: AgentRun[];
}

export function groupRuns(runs: AgentRun[], filter: RunFilter = 'all'): GroupedRuns {
  const r = runs.filter((x) => x.status === 'running' || x.status === 'pending' || x.status === 'retrying');
  const d = runs.filter((x) => x.status === 'completed');
  const f = runs.filter((x) => x.status === 'failed');
  return {
    running: r,
    done: filter === 'all' || filter === 'done' ? d : [],
    failed: filter === 'all' || filter === 'failed' ? f : [],
  };
}
