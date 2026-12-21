import { useCallback, useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  ArrowLeftIcon,
  WarningCircleIcon as Alert02Icon,
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  PlayIcon,
  CheckIcon as Tick02Icon,
  TrayIcon,
  UsersThreeIcon as UserGroupIcon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import AgentBot, { agentBotRunState } from '../../components/agentic/AgentBot';
import { ApprovalRow } from '../../packages/agent-ui/approval/ToolApproval';
import { useAgentRunStore } from '../../store/agentRunStore';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import {
  supervisionBoard,
  supervisionCancelTask,
  supervisionCreateTask,
  supervisionDispatch,
  supervisionInbox,
  supervisionPauseWorker,
  supervisionRequestGate,
  supervisionResolveGate,
  supervisionResumeWorker,
  type SupervisionBoard,
  type SupervisionGate,
  type SupervisionInboxEntry,
  type SupervisionTask,
} from '../../lib/api/supervision';
import {
  deliveryProblems,
  deliveryRows,
  deliveryTone,
  latestDispatchByTask,
  messagesByTask,
  statusTone,
} from './board';
import {
  getSubAgentResult,
  getSubAgentTranscript,
  type SubAgentResult,
  type SubAgentTurn,
} from '../../lib/api/swarm';
import {
  formatDuration,
  formatWhen,
  messageKindLabel,
} from '../canvas/conversation/delegationDetail';

/** Supervisor - Task/Dispatch/Message/Gate cards over the swarm runner. */

const EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];

function Chip({ status }: { status: string }) {
  const color = statusTone(status);
  return (
    <span
      className="haw-sup-chip"
      style={{
        color,
        background: `color-mix(in srgb, ${color} 10%, transparent)`,
        borderColor: `color-mix(in srgb, ${color} 30%, transparent)`,
      }}
    >
      {status || 'queued'}
    </span>
  );
}

function rel(ms: number): string {
  const s = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  return `${Math.floor(s / 3600)}h`;
}

type SubAgentToolRow = NonNullable<NonNullable<SubAgentTurn['parts']>['tools']>[number];

function toolArgumentText(value: unknown): string {
  if (value === undefined || value === null) return '';
  if (typeof value === 'string') return value.trim() && value !== 'null' ? value : '';
  try {
    const rendered = JSON.stringify(value, null, 2);
    return rendered && rendered !== '{}' && rendered !== 'null' ? rendered : '';
  } catch {
    return '';
  }
}

function TranscriptToolRow({ tool }: { tool: SubAgentToolRow }) {
  const status = (tool.status ?? 'pending').trim().toLowerCase();
  const tone =
    status === 'error' || status === 'failed'
      ? 'error'
      : status === 'ok' || status === 'success'
        ? 'ok'
        : 'pending';
  const args = toolArgumentText(tool.arguments);
  const output = tool.output?.trim() ?? '';
  const icon =
    tone === 'error' ? Alert02Icon : tone === 'ok' ? Tick02Icon : PlayIcon;
  return (
    <details className="haw-sup-tool" data-status={tone}>
      <summary>
        <PhosphorIcon icon={icon} size={11} strokeWidth={2} color="currentColor" />
        <span className="haw-sup-tool-name">{tool.name ?? 'tool'}</span>
        <span className="haw-sup-tool-status">{status || 'pending'}</span>
      </summary>
      {args && (
        <pre className="haw-sup-tool-pre" data-kind="arguments">
          {args}
        </pre>
      )}
      {output && (
        <pre className="haw-sup-tool-pre" data-kind="output">
          {output}
        </pre>
      )}
    </details>
  );
}

function TranscriptTurn({ turn }: { turn: SubAgentTurn }) {
  const role = turn.role === 'user' || turn.role === 'assistant' ? turn.role : 'system';
  const tools = Array.isArray(turn.parts?.tools) ? turn.parts.tools : [];
  const reasoning = turn.parts?.reasoning?.trim() ?? '';
  const content =
    (turn.content ?? '').trim() ||
    (role === 'assistant' ? (turn.parts?.text ?? '').trim() : '');
  const time = typeof turn.ts === 'number' ? formatWhen(turn.ts) : null;
  return (
    <article className="haw-sup-chat-msg" data-role={role}>
      <div className="haw-sup-chat-meta">
        <span className="haw-sup-chat-role">
          {role === 'user' ? 'You' : role === 'assistant' ? 'Worker' : 'System'}
        </span>
        {time && <span className="haw-sup-chat-time">{time}</span>}
      </div>
      {reasoning && (
        <details className="haw-sup-reasoning">
          <summary>Reasoning</summary>
          <p>{reasoning}</p>
        </details>
      )}
      {content && <div className="haw-sup-chat-body">{content}</div>}
      {tools.length > 0 && (
        <div className="haw-sup-chat-tools">
          {tools.map((tool, index) => (
            <TranscriptToolRow key={tool.call_id ?? `tool-${index}`} tool={tool} />
          ))}
        </div>
      )}
    </article>
  );
}

export default function SupervisorPanel({ projectDir }: { projectDir: string | null }) {
  const [board, setBoard] = useState<SupervisionBoard>({
    tasks: [],
    dispatches: [],
    messages: [],
    gates: [],
  });
  const [inbox, setInbox] = useState<SupervisionInboxEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busyTask, setBusyTask] = useState<string | null>(null);
  const [newTitle, setNewTitle] = useState('');
  const [newDescription, setNewDescription] = useState('');
  const [newKind, setNewKind] = useState('edit');
  const [gateFor, setGateFor] = useState<string | null>(null);
  const [gateTitle, setGateTitle] = useState('');
  const [gateReason, setGateReason] = useState('');
  const [openTaskId, setOpenTaskId] = useState<string | null>(null);
  const [subResult, setSubResult] = useState<SubAgentResult | null>(null);
  const [subResultLoading, setSubResultLoading] = useState(false);
  const [transcript, setTranscript] = useState<SubAgentTurn[]>([]);
  const [transcriptLoading, setTranscriptLoading] = useState(false);

  const runs = useAgentRunStore((s) => s.runs);
  const approvals = useAgentRunStore((s) => s.approvals);

  const refresh = useCallback(async () => {
    if (!projectDir) {
      setBoard({ tasks: [], dispatches: [], messages: [], gates: [] });
      setInbox([]);
      return;
    }
    setLoading(true);
    try {
      const [nextBoard, nextInbox] = await Promise.all([
        supervisionBoard(projectDir),
        supervisionInbox({ projectDir }).catch(() => [] as SupervisionInboxEntry[]),
      ]);
      setBoard(nextBoard);
      setInbox(nextInbox);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [projectDir]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    let timer: number | null = null;
    const schedule = () => {
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        void refresh();
      }, 150);
    };
    const offs = [
      'supervision.task',
      'supervision.dispatch',
      'supervision.message',
      'supervision.gate',
      'supervision.inbox',
      'session.subagent.ended',
      'session.subagent.failed',
    ].map((name) => globalEventBus.on(name, schedule));
    if (timer !== null) window.clearTimeout(timer);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      for (const off of offs) off();
    };
  }, [refresh]);

  const latestDispatch = useMemo(
    () => latestDispatchByTask(board.dispatches),
    [board.dispatches],
  );

  const messagesForTask = useMemo(
    () => messagesByTask(board.messages),
    [board.messages],
  );

  const runBySubAgent = useMemo(() => {
    const map = new Map<string, (typeof runs)[number]>();
    for (const run of runs) map.set(run.id, run);
    return map;
  }, [runs]);

  const pendingGates = board.gates.filter((g) => g.status === 'pending');

  const openTask = openTaskId ? board.tasks.find((t) => t.id === openTaskId) ?? null : null;
  const openDispatch = openTask ? latestDispatch.get(openTask.id) : undefined;
  const openSubAgentId = openDispatch?.sub_agent_id;

  useEffect(() => {
    if (!projectDir || !openSubAgentId) {
      setSubResult(null);
      setSubResultLoading(false);
      return;
    }
    let cancelled = false;
    setSubResultLoading(true);
    getSubAgentResult(projectDir, openSubAgentId)
      .then((result) => {
        if (!cancelled) setSubResult(result);
      })
      .catch(() => {
        if (!cancelled) setSubResult(null);
      })
      .finally(() => {
        if (!cancelled) setSubResultLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [projectDir, openSubAgentId]);

  useEffect(() => {
    if (!projectDir || !openSubAgentId) {
      setTranscript([]);
      setTranscriptLoading(false);
      return;
    }
    let cancelled = false;
    let timer: number | null = null;
    // Do not show the previously opened worker's transcript while the new
    // task's rows load.
    setTranscript([]);
    const load = () => {
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        getSubAgentTranscript(projectDir, openSubAgentId)
          .then((turns) => {
            if (!cancelled) setTranscript(turns);
          })
          .catch(() => {
            /* keep the last known transcript on a transient read failure */
          });
      }, 120);
    };
    setTranscriptLoading(true);
    getSubAgentTranscript(projectDir, openSubAgentId)
      .then((turns) => {
        if (!cancelled) setTranscript(turns);
      })
      .catch(() => {
        if (!cancelled) setTranscript([]);
      })
      .finally(() => {
        if (!cancelled) setTranscriptLoading(false);
      });
    // Turn rows are written per model turn, before/after each tool batch, so a
    // debounced refetch on the worker's own progress/lifecycle events keeps the
    // open thread current without polling while it is idle.
    const offs = [
      'session.subagent.progress',
      'session.subagent.ended',
      'session.subagent.failed',
    ].map((name) => globalEventBus.on(name, () => load()));
    return () => {
      cancelled = true;
      if (timer !== null) window.clearTimeout(timer);
      for (const off of offs) off();
    };
  }, [projectDir, openSubAgentId]);

  const create = useCallback(async () => {
    if (!projectDir || !newTitle.trim() || !newDescription.trim()) return;
    setBusyTask('new');
    try {
      await supervisionCreateTask({
        projectDir,
        title: newTitle.trim(),
        description: newDescription.trim(),
        kind: newKind,
      });
      setNewTitle('');
      setNewDescription('');
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusyTask(null);
    }
  }, [newDescription, newKind, newTitle, projectDir, refresh]);

  const dispatch = useCallback(
    async (task: SupervisionTask) => {
      setBusyTask(task.id);
      try {
        await supervisionDispatch(task.id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [refresh],
  );

  const pauseWorker = useCallback(
    async (task: SupervisionTask) => {
      setBusyTask(task.id);
      try {
        await supervisionPauseWorker(task.id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [refresh],
  );

  const resumeWorker = useCallback(
    async (task: SupervisionTask) => {
      setBusyTask(task.id);
      try {
        await supervisionResumeWorker(task.id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [refresh],
  );

  const cancelTask = useCallback(
    async (task: SupervisionTask) => {
      setBusyTask(task.id);
      try {
        await supervisionCancelTask(task.id);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [refresh],
  );

  const requestGate = useCallback(
    async (task: SupervisionTask) => {
      if (!gateTitle.trim() || !gateReason.trim()) return;
      setBusyTask(task.id);
      try {
        await supervisionRequestGate({
          taskId: task.id,
          title: gateTitle.trim(),
          reason: gateReason.trim(),
          dispatchId: latestDispatch.get(task.id)?.id,
        });
        setGateFor(null);
        setGateTitle('');
        setGateReason('');
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [gateReason, gateTitle, latestDispatch, refresh],
  );

  const resolveGate = useCallback(
    async (gate: SupervisionGate, approved: boolean) => {
      setBusyTask(gate.task_id);
      try {
        await supervisionResolveGate(gate.id, approved);
        await refresh();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusyTask(null);
      }
    },
    [refresh],
  );

  if (!projectDir) {
    return (
      <div className="haw-empty-state">
        <span>No project available</span>
        <span className="haw-empty-sub">Add a project to supervise workers.</span>
      </div>
    );
  }

  if (openTask) {
    const dispatchRow = openDispatch;
    const live = dispatchRow ? runBySubAgent.get(dispatchRow.sub_agent_id) : undefined;
    const threadMessages = messagesForTask.get(openTask.id) ?? [];
    const summary = subResult?.summary?.trim() || dispatchRow?.summary?.trim() || '';
    const errorText = subResult?.error?.trim() || dispatchRow?.error?.trim() || '';
    const files =
      subResult && subResult.modified_files.length > 0
        ? subResult.modified_files
        : dispatchRow?.changed_files ?? [];
    const turns = live?.turnsUsed ?? subResult?.turns_used ?? null;
    const active = openTask.status === 'running' || dispatchRow?.status === 'running';
    const showOutput =
      Boolean(subResult?.output?.trim()) && subResult!.output.trim() !== summary;

    return (
      <div className="haw-sup haw-sup-thread">
        <div className="haw-sup-thread-head">
          <button
            type="button"
            className="haw-mini-btn"
            onClick={() => setOpenTaskId(null)}
            aria-label="Back to tasks"
          >
            <PhosphorIcon icon={ArrowLeftIcon} size={12} strokeWidth={1.8} color="currentColor" />
            Back
          </button>
          <span className="haw-sup-card-title">{openTask.title}</span>
          <Chip status={openTask.status} />
        </div>

        <div className="haw-sup-meta">
          <span>kind: {openTask.kind}</span>
          {openTask.worktree && <span title={openTask.worktree}>worktree</span>}
          {dispatchRow && <span title={dispatchRow.sub_agent_id}>worker {dispatchRow.sub_agent_id}</span>}
          {turns !== null && turns > 0 && (
            <span>
              {turns} {turns === 1 ? 'turn' : 'turns'}
              {subResult ? ` / ${subResult.turns_used}` : ''}
            </span>
          )}
          {subResult && subResult.tokens_used > 0 && <span>{subResult.tokens_used} tokens</span>}
          {subResult && formatDuration(subResult.time_ms) && <span>{formatDuration(subResult.time_ms)}</span>}
        </div>

        {live && (
          <div className="haw-sup-worker-progress" role="status">
            <AgentBot kind={live.kind} state={agentBotRunState(live.status)} />
            <span>
              {live.currentTool ?? 'working'} · turn {live.turnsUsed}
            </span>
          </div>
        )}

        <div className="haw-sup-thread-messages" aria-label="Worker chat transcript">
          <div className="haw-sup-section-label">Transcript</div>
          {transcript.length === 0 ? (
            <>
              <div className="haw-sup-turn" data-role="user">
                <span className="haw-sup-turn-label">Task</span>
                <p className="haw-sup-turn-body">{openTask.description}</p>
              </div>
              <div className="haw-sup-muted">
                {transcriptLoading
                  ? 'Loading transcript…'
                  : active
                    ? 'Waiting for the worker’s first model turn…'
                    : 'No chat transcript was recorded for this worker (runs from before transcripts were persisted only have the task and result).'}
              </div>
            </>
          ) : (
            transcript.map((turn) => <TranscriptTurn key={turn.seq} turn={turn} />)
          )}
          {active && transcript.length > 0 && (
            <div className="haw-sup-muted">Worker is still running…</div>
          )}
        </div>

        {threadMessages.length > 0 && (
          <details className="haw-sup-log">
            <summary>Supervisor log · {threadMessages.length}</summary>
            <div className="haw-sup-thread-messages">
              {threadMessages.map((m) => (
                <div key={m.id} className="haw-sup-message" data-kind={m.kind}>
                  <span className="haw-sup-message-kind">{messageKindLabel(m.kind)}</span>
                  <span className="haw-sup-thread-msg-body" title={formatWhen(m.created_at_ms) ?? undefined}>
                    {m.body}
                  </span>
                  <span className="haw-sup-thread-msg-time">{rel(m.created_at_ms)} ago</span>
                </div>
              ))}
            </div>
          </details>
        )}

        <div className="haw-sup-thread-result">
          <div className="haw-sup-section-label">Result</div>
          {errorText && <div className="haw-sup-worker-error" role="alert">{errorText}</div>}
          {summary && <div className="haw-sup-worker-summary">{summary}</div>}
          {subResult && subResult.findings.length > 0 && (
            <ul className="haw-sup-findings">
              {subResult.findings.map((finding, index) => (
                <li key={`${finding.file ?? finding.finding_type}:${index}`}>
                  <span>{finding.description || finding.details || finding.finding_type || 'Finding'}</span>
                  {finding.file && <code title={finding.file}> {finding.file}</code>}
                </li>
              ))}
            </ul>
          )}
          {files.length > 0 && (
            <div className="haw-sup-files">
              {files.map((f) => (
                <span key={f} className="haw-sup-file" title={f}>{f}</span>
              ))}
            </div>
          )}
          {showOutput && <pre className="haw-sup-output">{subResult!.output}</pre>}
          {!summary && !errorText && !showOutput && (
            <div className="haw-sup-muted">
              {subResultLoading
                ? 'Loading result…'
                : active
                  ? 'Worker is still running…'
                  : dispatchRow
                    ? 'No result recorded.'
                    : 'Not dispatched yet.'}
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="haw-sup">
      <div className="haw-sup-head">
        <div>
          <div className="haw-sup-title">
            <PhosphorIcon icon={UserGroupIcon} size={14} strokeWidth={1.7} color="var(--accent)" />
            Supervisor
          </div>
          <div className="haw-sup-sub">
            Task → Dispatch → worker_done. Crew can also create tasks with <code>delegate_task</code>.
          </div>
        </div>
        <span className="haw-sup-count">{board.tasks.length} tasks · {pendingGates.length} gates</span>
      </div>

      <form
        className="haw-sup-create"
        onSubmit={(e) => {
          e.preventDefault();
          void create();
        }}
      >
        <input
          value={newTitle}
          onChange={(e) => setNewTitle(e.target.value)}
          placeholder="Task title"
          className="haw-task-input"
        />
        <input
          value={newDescription}
          onChange={(e) => setNewDescription(e.target.value)}
          placeholder="What should the worker do?"
          className="haw-task-input haw-grow"
        />
        <select value={newKind} onChange={(e) => setNewKind(e.target.value)} className="haw-sup-select">
          <option value="edit">edit</option>
          <option value="research">research</option>
          <option value="verify">verify</option>
        </select>
        <button
          type="submit"
          className="haw-task-submit"
          disabled={busyTask === 'new' || !newTitle.trim() || !newDescription.trim()}
        >
          <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.8} color="currentColor" />
          Create
        </button>
      </form>

      {error && <div className="haw-sup-error">{error}</div>}
      {loading && board.tasks.length === 0 && (
        <div className="haw-sup-muted">
          <Loader variant="lattice" size="sm" />
        </div>
      )}

      {!loading && board.tasks.length === 0 && (
        <div className="haw-empty-state">
          <span>No supervised tasks</span>
          <span className="haw-empty-sub">
            Create one above, or let the agent dispatch one with <code>delegate_task</code>.
          </span>
        </div>
      )}

      <div className="haw-sup-grid">
        {board.tasks.map((task) => {
          const dispatchRow = latestDispatch.get(task.id);
          const live = dispatchRow ? runBySubAgent.get(dispatchRow.sub_agent_id) : undefined;
          const messages = (messagesForTask.get(task.id) ?? []).slice(0, 4);
          const gate = pendingGates.find((g) => g.task_id === task.id);
          return (
            <motion.article
              key={task.id}
              layout
              initial={{ opacity: 0, y: 5 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.18, ease: EASE }}
              className="haw-sup-card"
              data-status={task.status}
            >
              <header className="haw-sup-card-head">
                <span className="haw-sup-card-title">{task.title}</span>
                <Chip status={task.status} />
              </header>
              <p className="haw-sup-card-desc">{task.description}</p>
              <div className="haw-sup-meta">
                <span>kind: {task.kind}</span>
                {task.worktree && <span title={task.worktree}>worktree</span>}
                <span>{rel(task.updated_at_ms)} ago</span>
              </div>

              {dispatchRow && (
                <div className="haw-sup-worker">
                  <div className="haw-sup-worker-head">
                    <PhosphorIcon icon={UserGroupIcon} size={12} strokeWidth={1.7} color="currentColor" />
                    <span className="haw-sup-worker-id">{dispatchRow.sub_agent_id}</span>
                    <Chip
                      status={
                        dispatchRow.status === 'paused'
                          ? 'paused'
                          : live?.status ?? dispatchRow.status
                      }
                    />
                  </div>
                  {dispatchRow.status === 'paused' ? (
                    <div className="haw-sup-worker-progress">
                      <PhosphorIcon icon={Alert02Icon} size={10} strokeWidth={1.8} color="var(--warning)" />
                      <span>paused at checkpoint</span>
                    </div>
                  ) : live ? (
                    <div className="haw-sup-worker-progress">
                      <AgentBot kind={live.kind} state={agentBotRunState(live.status)} />
                      <span>{live.currentTool ?? 'working'} · turn {live.turnsUsed}</span>
                    </div>
                  ) : null}
                  {dispatchRow.summary && <div className="haw-sup-worker-summary">{dispatchRow.summary}</div>}
                  {dispatchRow.error && <div className="haw-sup-worker-error">{dispatchRow.error}</div>}
                  {dispatchRow.changed_files.length > 0 && (
                    <div className="haw-sup-files">
                      {dispatchRow.changed_files.slice(0, 6).map((f) => (
                        <span key={f} className="haw-sup-file">{f}</span>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {messages.length > 0 && (
                <div className="haw-sup-messages">
                  {messages.map((m) => (
                    <div key={m.id} className="haw-sup-message" data-kind={m.kind}>
                      <span className="haw-sup-message-kind">{m.kind}</span>
                      <span className="haw-sup-message-body">{m.body.split('\n').slice(0, 3).join(' ')}</span>
                    </div>
                  ))}
                </div>
              )}

              {gate && (
                <div className="haw-sup-gate">
                  <div className="haw-sup-gate-title">
                    <PhosphorIcon icon={Alert02Icon} size={12} strokeWidth={1.8} color="var(--warning)" />
                    {gate.title}
                  </div>
                  <div className="haw-sup-gate-reason">{gate.reason}</div>
                  <div className="haw-sup-gate-actions">
                    <button
                      type="button"
                      className="haw-mini-btn"
                      disabled={busyTask === task.id}
                      onClick={() => void resolveGate(gate, true)}
                    >
                      <PhosphorIcon icon={Tick02Icon} size={11} strokeWidth={2} color="currentColor" />
                      Approve
                    </button>
                    <button
                      type="button"
                      className="haw-mini-btn haw-danger"
                      disabled={busyTask === task.id}
                      onClick={() => void resolveGate(gate, false)}
                    >
                      <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={2} color="currentColor" />
                      Deny
                    </button>
                  </div>
                </div>
              )}

              {gateFor === task.id ? (
                <div className="haw-sup-gate-form">
                  <input
                    value={gateTitle}
                    onChange={(e) => setGateTitle(e.target.value)}
                    placeholder="Decision needed"
                    className="haw-task-input"
                  />
                  <input
                    value={gateReason}
                    onChange={(e) => setGateReason(e.target.value)}
                    placeholder="Why should work stop?"
                    className="haw-task-input"
                  />
                  <div className="haw-sup-gate-actions">
                    <button type="button" className="haw-mini-btn" onClick={() => setGateFor(null)}>
                      Cancel
                    </button>
                    <button
                      type="button"
                      className="haw-mini-btn haw-primary"
                      disabled={!gateTitle.trim() || !gateReason.trim()}
                      onClick={() => void requestGate(task)}
                    >
                      Create gate
                    </button>
                  </div>
                </div>
              ) : (
                <div className="haw-sup-actions">
                  <button
                    type="button"
                    className="haw-mini-btn"
                    disabled={
                      busyTask === task.id ||
                      Boolean(gate) ||
                      dispatchRow?.status === 'running' ||
                      dispatchRow?.status === 'paused'
                    }
                    onClick={() => void dispatch(task)}
                    title={gate ? 'Resolve the gate first' : 'Dispatch a worker'}
                  >
                    <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.8} color="currentColor" />
                    Dispatch
                  </button>
                  {dispatchRow?.status === 'running' && (
                    <button
                      type="button"
                      className="haw-mini-btn"
                      disabled={busyTask === task.id}
                      onClick={() => void pauseWorker(task)}
                      title="Pause at the next checkpoint"
                    >
                      Pause
                    </button>
                  )}
                  {dispatchRow?.status === 'paused' && (
                    <button
                      type="button"
                      className="haw-mini-btn"
                      disabled={busyTask === task.id || Boolean(gate)}
                      onClick={() => void resumeWorker(task)}
                      title={
                        gate
                          ? 'Approve the gate to resume'
                          : 'Resume from the checkpoint'
                      }
                    >
                      Resume
                    </button>
                  )}
                  {(task.status === 'running' ||
                    task.status === 'blocked' ||
                    dispatchRow?.status === 'running' ||
                    dispatchRow?.status === 'paused') && (
                    <button
                      type="button"
                      className="haw-mini-btn haw-danger"
                      disabled={busyTask === task.id}
                      onClick={() => void cancelTask(task)}
                      title="Stop this worker and drop its pending results"
                    >
                      <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={2} color="currentColor" />
                      Cancel
                    </button>
                  )}
                  <button
                    type="button"
                    className="haw-mini-btn"
                    disabled={Boolean(gate)}
                    onClick={() => setGateFor(task.id)}
                    title={
                      gate
                        ? 'Resolve the pending gate first'
                        : dispatchRow?.status === 'running'
                          ? 'Pause the worker at its next checkpoint for a decision'
                          : 'Create a decision gate'
                    }
                  >
                    <PhosphorIcon icon={Alert02Icon} size={11} strokeWidth={1.8} color="currentColor" />
                    Gate
                  </button>
                  <button
                    type="button"
                    className="haw-mini-btn"
                    onClick={() => setOpenTaskId(task.id)}
                    title="Open this task as a thread"
                    aria-label={`View thread for ${task.title}`}
                  >
                    <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.8} color="currentColor" />
                    View thread
                  </button>
                  <span className="haw-sup-msgcount" title="Messages">
                    <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.7} color="currentColor" />
                    {messagesForTask.get(task.id)?.length ?? 0}
                  </span>
                </div>
              )}
            </motion.article>
          );
        })}
      </div>

      <section className="haw-sup-inbox">
        <div className="haw-sup-inbox-head">
          <span>
            <PhosphorIcon icon={Alert02Icon} size={12} strokeWidth={1.8} color="var(--warning)" />
            Approval inbox
          </span>
          <span>{approvals.length}</span>
        </div>
        {approvals.length === 0 && <div className="haw-sup-muted">No worker is waiting on a tool approval.</div>}
        <AnimatePresence initial={false}>
          {approvals.map((a) => (
            <motion.div key={a.approvalId} layout initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
              <ApprovalRow request={a} />
            </motion.div>
          ))}
        </AnimatePresence>
      </section>

      <section className="haw-sup-inbox">
        <div className="haw-sup-inbox-head">
          <span>
            <PhosphorIcon icon={TrayIcon} size={12} strokeWidth={1.8} color="var(--text-dim)" />
            Worker delivery
          </span>
          <span>{deliveryProblems(inbox).length}</span>
        </div>
        {inbox.length === 0 && (
          <div className="haw-sup-muted">Every worker result reached its thread.</div>
        )}
        {deliveryRows(inbox).map((entry) => (
          <div
            key={entry.id}
            className="haw-sup-message"
            data-kind={deliveryTone(entry.status)}
            title={entry.last_error ?? entry.body}
          >
            <span className="haw-sup-message-kind">{entry.status}</span>
            <span className="haw-sup-message-body">
              {entry.last_error ?? entry.summary ?? entry.error ?? entry.task_id}
            </span>
          </div>
        ))}
      </section>
    </div>
  );
}
