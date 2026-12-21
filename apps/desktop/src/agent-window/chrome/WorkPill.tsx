import { useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ChatCircleDotsIcon as CommentAdd01Icon,
  SquaresFourIcon as GridViewIcon,
  TerminalIcon,
} from '@phosphor-icons/react';
import AgentBot, { agentBotFor, agentBotRunState } from '../../components/agentic/AgentBot';
import { shellJobCancel, shellJobList, type ShellJob } from '../../lib/api/shellJobs';
import { useAgentRunStore } from '../../store/agentRunStore';

/**
 * One compact status pill for work that is not in the current turn: background
 * shells and delegated sub-agents, scoped to the current chat.
 */
export default function WorkPill({
  threadId = null,
  sessionId = null,
  sessionIds = [],
  onInspect,
}: {
  threadId?: string | null;
  sessionId?: string | null;
  sessionIds?: readonly string[];
  onInspect?: (runId: string) => void;
}) {
  const runs = useAgentRunStore((s) => s.runs);
  const [jobs, setJobs] = useState<ShellJob[]>([]);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let alive = true;
    const load = () => {
      void shellJobList()
        .then((list) => {
          if (alive) setJobs(list);
        })
        .catch(() => {});
    };
    load();
    const timer = window.setInterval(load, 4000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    const onDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const sessionScope = new Set([...sessionIds, threadId, sessionId]);
  const activeJobs = jobs.filter(
    (job) =>
      job.status === 'running' &&
      !!job.owner_session &&
      sessionScope.has(job.owner_session),
  );
  const activeRuns = runs.filter(
    (run) =>
      (run.status === 'running' || run.status === 'pending' || run.status === 'retrying') &&
      !!run.parentSessionId &&
      sessionScope.has(run.parentSessionId),
  );
  const total = activeJobs.length + activeRuns.length;
  if (total === 0) return null;

  const parts: string[] = [];
  if (activeJobs.length > 0) {
    parts.push(`${activeJobs.length} shell${activeJobs.length === 1 ? '' : 's'}`);
  }
  if (activeRuns.length > 0) {
    parts.push(`${activeRuns.length} agent${activeRuns.length === 1 ? '' : 's'}`);
  }
  const label = parts.join(' · ');
  const icon =
    activeJobs.length > 0 && activeRuns.length > 0
      ? GridViewIcon
      : activeJobs.length > 0
        ? TerminalIcon
        : CommentAdd01Icon;

  return (
    <div className="haw-work-pill-wrap" ref={rootRef}>
      <button
        type="button"
        className="haw-work-pill"
        aria-expanded={open}
        aria-label={`${label} — open background work`}
        onClick={() => setOpen((value) => !value)}
      >
        {activeRuns.length > 0 && activeJobs.length === 0 ? (
          <AgentBot kind={activeRuns[0].kind} state={agentBotRunState(activeRuns[0].status)} />
        ) : (
          <PhosphorIcon icon={icon} size={16} strokeWidth={1.8} color="currentColor" filled={open} />
        )}
        <span>{label}</span>
      </button>

      {open && (
        <div className="haw-work-popover" role="region" aria-label="Background work">
          {activeJobs.length > 0 && (
            <section>
              <h4>Shells</h4>
              {activeJobs.map((job) => (
                <div key={job.job_id} className="haw-work-row">
                  <span className="haw-work-dot" data-state="running" />
                  <div className="haw-work-copy">
                    <span className="haw-work-title" title={job.command}>
                      {job.command}
                    </span>
                    <span className="haw-work-meta">
                      pid {job.pid} · {job.timeout_secs}s timeout
                    </span>
                  </div>
                  <button
                    type="button"
                    className="haw-work-action"
                    onClick={() => {
                      void shellJobCancel(job.job_id).then(() => setJobs((prev) => prev.filter((item) => item.job_id !== job.job_id)));
                    }}
                  >
                    Stop
                  </button>
                </div>
              ))}
            </section>
          )}

          {activeRuns.length > 0 && (
            <section>
              <h4>Sub-agents</h4>
              {activeRuns.map((run) => (
                <button
                  key={run.id}
                  type="button"
                  className="haw-work-row haw-work-row-button"
                  onClick={() => {
                    setOpen(false);
                    onInspect?.(run.id);
                  }}
                >
                  <AgentBot kind={run.kind} state={agentBotRunState(run.status)} />
                  <div className="haw-work-copy">
                    <span className="haw-work-title">{run.goal}</span>
                    <span className="haw-work-meta">
                      {agentBotFor(run.kind).name} · {run.currentTool || run.status} · {run.turnsUsed} turns
                    </span>
                  </div>
                </button>
              ))}
            </section>
          )}
        </div>
      )}
    </div>
  );
}
