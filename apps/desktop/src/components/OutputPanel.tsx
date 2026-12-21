// Output panel - a read-only, append-only log of harness/build activity.
//
// Unlike the Terminal (interactive PTY) or Problems (structured diagnostics),
// this is a passive scrollback of events the backend already emits but that
// previously reached no UI: verification gate failures/passes, loop-guard
// interventions (blocked repeated tool calls, alternating-pattern warnings),
// and mid-session memory refreshes (see backend/src/agent/run_loop.rs).
//
// Modeled after VS Code's Output panel: one scrolling channel, filterable by
// source, with a Clear action. No task-runner exists yet in HARU (see
// AGENTS.md / AGENTIC_HARNESS_COMPARISON.md) - this is intentionally scoped
// to surfacing events that already exist rather than inventing a build-task
// abstraction prematurely.
import { useEffect, useRef, useState, useCallback, memo } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  TrashIcon as Delete02Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  WarningCircleIcon as AlertCircleIcon,
  WarningCircleIcon as Alert02Icon,
  InfoIcon as InformationCircleIcon,
} from '@phosphor-icons/react';
import { globalEventBus } from '../lib/agent/stream/event-bus';
import './output-panel.css';

type OutputLevel = 'info' | 'warning' | 'error' | 'success';

interface OutputLine {
  id: number;
  ts: number;
  level: OutputLevel;
  source: string;
  text: string;
}

const MAX_LINES = 2000;
let nextId = 0;

function levelIcon(level: OutputLevel) {
  switch (level) {
    case 'error': return { icon: AlertCircleIcon, color: 'var(--error)' };
    case 'warning': return { icon: Alert02Icon, color: 'var(--warning)' };
    case 'success': return { icon: CheckmarkCircle02Icon, color: 'var(--success)' };
    default: return { icon: InformationCircleIcon, color: 'var(--text-dim)' };
  }
}

function formatTime(ts: number): string {
  const d = new Date(ts);
  return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

export default memo(function OutputPanel() {
  const [lines, setLines] = useState<OutputLine[]>([]);
  const listRef = useRef<HTMLDivElement>(null);
  const autoScrollRef = useRef(true);

  const append = useCallback((level: OutputLevel, source: string, text: string) => {
    setLines((prev) => {
      const next = [...prev, { id: nextId++, ts: Date.now(), level, source, text }];
      return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
    });
  }, []);

  useEffect(() => {
    const unsubs = [
      globalEventBus.on('agent-stream:verification_failed', (ev: unknown) => {
        const e = ev as { cycle?: number; max_cycles?: number; errors?: string };
        append('error', 'verification', `Verification failed (cycle ${e.cycle}/${e.max_cycles}):\n${e.errors ?? ''}`);
      }),
      globalEventBus.on('session.verification.passed', (ev: unknown) => {
        const e = ev as { cycles?: number };
        append('success', 'verification', `Verification passed after ${e.cycles ?? 0} fix cycle(s).`);
      }),
      globalEventBus.on('session.tool.blocked', (ev: unknown) => {
        const e = ev as { name?: string; reason?: string };
        append('warning', 'loop-guard', `Blocked repeated call to ${e.name ?? 'tool'}: ${e.reason ?? ''}`);
      }),
      globalEventBus.on('session.loop.alternating', (ev: unknown) => {
        const e = ev as { tool_a?: string; tool_b?: string; cycles?: number };
        append('warning', 'loop-guard', `Alternating between ${e.tool_a} and ${e.tool_b} for ${e.cycles} cycles - nudged the model to change strategy.`);
      }),
      globalEventBus.on('session.memory.refreshed', (ev: unknown) => {
        const e = ev as { constraints_added?: number };
        append('info', 'memory', `Refreshed constraints mid-session (+${e.constraints_added ?? 0} newly relevant).`);
      }),
      globalEventBus.on('agent-stream:error', (ev: unknown) => {
        const e = ev as { message?: string };
        append('error', 'session', e.message ?? 'Session error');
      }),
    ];
    return () => unsubs.forEach((u) => u());
  }, [append]);

  // Auto-scroll to bottom unless the user has scrolled up to read history.
  useEffect(() => {
    if (autoScrollRef.current && listRef.current) {
      listRef.current.scrollTop = listRef.current.scrollHeight;
    }
  }, [lines]);

  const handleScroll = () => {
    const el = listRef.current;
    if (!el) return;
    autoScrollRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
  };

  return (
    <div className="output-panel">
      <div className="output-toolbar">
        <span className="output-title">Output</span>
        <span className="output-count">{lines.length} line{lines.length !== 1 ? 's' : ''}</span>
        <button className="output-clear-btn" onClick={() => setLines([])} title="Clear output">
          <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.5} />
        </button>
      </div>
      <div className="output-list" ref={listRef} onScroll={handleScroll}>
        {lines.length === 0 ? (
          <div className="output-empty">
            No output yet. Verification results and loop-guard interventions from agent sessions appear here.
          </div>
        ) : (
          lines.map((line) => {
            const { icon, color } = levelIcon(line.level);
            return (
              <div key={line.id} className="output-line">
                <span className="output-time">{formatTime(line.ts)}</span>
                <PhosphorIcon icon={icon} size={12} strokeWidth={1.5} color={color} style={{ flexShrink: 0, marginTop: 2 }} />
                <span className="output-source">[{line.source}]</span>
                <span className="output-text">{line.text}</span>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
});
