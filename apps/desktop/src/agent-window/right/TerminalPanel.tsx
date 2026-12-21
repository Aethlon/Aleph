import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { TerminalInstance } from '../../features/terminal/TerminalInstance';
import { shellJobCancel, shellJobList, type ShellJob } from '../../lib/api/shellJobs';
import { useSurfaceSwitch } from '../../lib/surfaceContext';

export interface CommandEntry {
  id: string;
  command: string;
  output?: string;
  status: string;
}

const JOB_STATUS_LABEL: Record<ShellJob['status'], string> = {
  running: 'Running',
  completed: 'Completed',
  failed: 'Failed',
  timed_out: 'Timed out',
  cancelled: 'Cancelled',
};

/**
 * Terminal — the commands this thread ran, plus the guarded background jobs
 * the backend owns. A job has a stable id, a timeout and a real cancel path;
 * the log path is the same file the agent tails.
 *
 * Space is deliberate: only running jobs are expanded, finished jobs sit
 * behind a one-line toggle, and command output is collapsed until asked for.
 * The transcript no longer turns into a wall of JSON from old commands.
 */
export default function TerminalPanel({ entries, root }: { entries: CommandEntry[]; root: string }) {
  const surfaceSwitch = useSurfaceSwitch();
  // The ADE stays mounted behind the IDE. Polling the job list (and letting the
  // embedded shell claim focus/geometry) is pure UI work, so it is suspended
  // while this surface is hidden. The PTY itself keeps running in the backend.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'agent';
  const [jobs, setJobs] = useState<ShellJob[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [showFinished, setShowFinished] = useState(false);
  const [showCommands, setShowCommands] = useState(false);
  const [openEntries, setOpenEntries] = useState<Set<string>>(new Set());

  const refresh = useCallback(async () => {
    try {
      setJobs(await shellJobList());
    } catch {
      // The command is unavailable before the backend registers it; the
      // terminal itself still works.
    }
  }, []);

  useEffect(() => {
    void refresh();
    if (!surfaceActive) return;
    const id = window.setInterval(() => void refresh(), 2500);
    return () => window.clearInterval(id);
  }, [refresh, surfaceActive]);

  const cancel = async (jobId: string) => {
    setBusy(jobId);
    try {
      await shellJobCancel(jobId);
      await refresh();
    } catch {
      // A job that already finished is not an error the user needs to chase.
      await refresh();
    } finally {
      setBusy(null);
    }
  };

  const toggleEntry = (id: string) => {
    setOpenEntries((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const runningJobs = jobs.filter((job) => job.status === 'running');
  const finishedJobs = jobs.filter((job) => job.status !== 'running');

  const jobRow = (job: ShellJob) => (
    <section key={job.job_id} className="haw-terminal-job" data-status={job.status}>
      <span className="haw-terminal-job-dot" aria-hidden="true" />
      <div className="haw-terminal-job-copy">
        <code title={job.command}>{job.command}</code>
        <span className="haw-terminal-job-meta" title={job.log_path}>
          {JOB_STATUS_LABEL[job.status]}
          {job.status === 'running' ? ` · ${job.timeout_secs}s timeout` : ''}
          {` · ${job.approval}`}
          {job.exit_code !== null && job.exit_code !== undefined ? ` · exit ${job.exit_code}` : ''}
          {` · ${job.job_id}`}
        </span>
      </div>
      {job.status === 'running' ? (
        <button
          type="button"
          className="haw-terminal-job-cancel"
          disabled={busy === job.job_id}
          onClick={() => void cancel(job.job_id)}
          title="Kill the process tree for this job"
        >
          {busy === job.job_id ? (
            <Loader size="xs" gap={2} />
          ) : (
            <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={2} color="currentColor" />
          )}
          Cancel
        </button>
      ) : (
        <span className="haw-terminal-job-state">{JOB_STATUS_LABEL[job.status]}</span>
      )}
    </section>
  );

  return (
    <div className="haw-terminal-panel">
      <div className="haw-agent-terminal">
        <TerminalInstance tabId="agent-shell" active={surfaceActive} cwd={root} projectPath={root} />
      </div>

      {(runningJobs.length > 0 || finishedJobs.length > 0) && (
        <div className="haw-terminal-jobs">
          {runningJobs.length > 0 && (
            <div className="haw-terminal-log-head">
              Background jobs
              <span>{runningJobs.length} running</span>
            </div>
          )}
          {runningJobs.map(jobRow)}
          {finishedJobs.length > 0 && (
            <>
              <button
                type="button"
                className="haw-terminal-jobs-toggle"
                aria-expanded={showFinished}
                onClick={() => setShowFinished((value) => !value)}
              >
                <PhosphorIcon
                  icon={ArrowDown01Icon}
                  size={10}
                  strokeWidth={2}
                  color="currentColor"
                  style={{ transform: showFinished ? 'rotate(180deg)' : 'none' }}
                />
                {showFinished
                  ? 'Hide finished jobs'
                  : `${finishedJobs.length} finished job${finishedJobs.length === 1 ? '' : 's'}`}
              </button>
              {showFinished && finishedJobs.map(jobRow)}
            </>
          )}
        </div>
      )}

      {entries.length > 0 && (
        <div className="haw-terminal-log" data-open={showCommands || undefined}>
          <button
            type="button"
            className="haw-terminal-log-head"
            aria-expanded={showCommands}
            onClick={() => setShowCommands((value) => !value)}
          >
            <span>
              Commands this thread ran
              <span className="haw-terminal-log-count">{entries.length}</span>
            </span>
            <PhosphorIcon
              icon={ArrowDown01Icon}
              size={10}
              strokeWidth={2}
              color="currentColor"
              style={{ transform: showCommands ? 'rotate(180deg)' : 'none', flexShrink: 0 }}
            />
          </button>
          {showCommands &&
            entries.map((entry) => {
              const open = openEntries.has(entry.id);
              return (
                <section key={entry.id} className="haw-terminal-entry" data-status={entry.status}>
                  <button
                    type="button"
                    className="haw-terminal-entry-head"
                    aria-expanded={open}
                    onClick={() => toggleEntry(entry.id)}
                    title={entry.command}
                  >
                    <span className="haw-terminal-prompt">$</span>
                    <code className={entry.status === 'running' ? 'haru-shimmer' : undefined}>
                      {entry.command}
                    </code>
                    <span className="haw-terminal-entry-status">{entry.status}</span>
                    <PhosphorIcon
                      icon={ArrowDown01Icon}
                      size={10}
                      strokeWidth={2}
                      color="currentColor"
                      style={{ transform: open ? 'rotate(180deg)' : 'none', flexShrink: 0 }}
                    />
                  </button>
                  {open && entry.output && <pre>{entry.output}</pre>}
                </section>
              );
            })}
        </div>
      )}
    </div>
  );
}
