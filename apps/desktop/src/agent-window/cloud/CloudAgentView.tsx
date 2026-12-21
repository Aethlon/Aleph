import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowClockwiseIcon,
  ArrowLeftIcon,
  ArrowRightIcon,
  ChatCircleDotsIcon,
  CheckCircleIcon,
  CircleNotchIcon,
  CloudIcon,
  PaperPlaneRightIcon,
  PlusIcon,
  ProhibitIcon,
  RobotIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import type { BotSummary, RunEvent, ThreadDetail, ThreadSummary } from '@aleph/ui';
import { toast } from 'sonner';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Modal } from '../../packages/ui/primitives/Modal';
import { Markdown } from '../../packages/markdown';
import { createCloudTransport } from '../../lib/transport/cloud';
import { markCloudSeen } from './cloudUnread';
import './cloud.css';

const { invoke, listen } = createCloudTransport();

type CloudStatus = {
  org?: { name?: string; slug?: string };
  role?: string;
  mode?: string;
  counts?: {
    installations?: number;
    repositories?: number;
    openPullRequests?: number;
    bots?: number;
    threads?: number;
    runs?: number;
    workspaces?: number;
    pendingApprovals?: number;
  };
  runners?: { configured?: boolean; mode?: string };
  sync?: { linked?: boolean; updatedAt?: string | null };
  error?: string;
};

const ACTIVE_STATUSES = new Set([
  'queued',
  'running',
  'waiting_approval',
  'in_progress',
  'starting',
  'pending',
]);

function isActive(status: string | null | undefined): boolean {
  return ACTIVE_STATUSES.has((status ?? '').trim().toLowerCase());
}

function statusTone(status: string | null | undefined): string {
  const value = (status ?? '').trim().toLowerCase();
  if (value === 'completed' || value === 'complete' || value === 'succeeded') return 'success';
  if (value === 'failed' || value === 'error') return 'error';
  if (value === 'cancelled' || value === 'canceled' || value === 'interrupted') return 'muted';
  if (isActive(value)) return 'active';
  return 'muted';
}

function statusLabel(status: string | null | undefined): string {
  const value = (status ?? 'idle').trim().replace(/[_-]+/g, ' ');
  if (!value) return 'Idle';
  return value.charAt(0).toUpperCase() + value.slice(1);
}

function formatWhen(value: string | null | undefined): string {
  if (!value) return '—';
  const ts = Date.parse(value);
  if (!Number.isFinite(ts)) return value;
  const diff = Date.now() - ts;
  if (diff < 60_000) return 'just now';
  if (diff < 3_600_000) return `${Math.round(diff / 60_000)}m ago`;
  if (diff < 86_400_000) return `${Math.round(diff / 3_600_000)}h ago`;
  return new Date(ts).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

function formatCost(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return '$0.00';
  return `$${value.toFixed(2)}`;
}

function errorText(cause: unknown, fallback: string): string {
  if (cause instanceof Error && cause.message.trim()) return cause.message.trim();
  if (typeof cause === 'string' && cause.trim()) return cause.trim();
  return fallback;
}

export default function CloudAgentView({ initialThreadId = null }: { initialThreadId?: string | null }) {
  const selected = useRef(initialThreadId);
  const [threads, setThreads] = useState<ThreadSummary[]>([]);
  const [bots, setBots] = useState<BotSummary[]>([]);
  const [status, setStatus] = useState<CloudStatus | null>(null);
  const [activeThreadId, setActiveThreadId] = useState<string | null>(initialThreadId);
  const [activeThread, setActiveThread] = useState<ThreadDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [loadingThread, setLoadingThread] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [createOpen, setCreateOpen] = useState(false);
  const [draftTitle, setDraftTitle] = useState('');
  const [draftPrompt, setDraftPrompt] = useState('');
  const [draftBotId, setDraftBotId] = useState('');
  const [creating, setCreating] = useState(false);
  const [reply, setReply] = useState('');
  const [sending, setSending] = useState(false);

  const loadThread = useCallback(async (id: string, silent = false) => {
    if (!silent) setLoadingThread(true);
    try {
      const detail = await invoke<ThreadDetail>('thread_get', { threadId: id });
      if (selected.current !== id) return;
      setActiveThread(detail);
      setError(null);
    } catch (cause) {
      if (selected.current !== id) return;
      if (!silent) setError(errorText(cause, 'Could not load this cloud task.'));
    } finally {
      if (!silent) setLoadingThread(false);
    }
  }, []);

  const loadAll = useCallback(
    async (manual = false) => {
      if (manual) setRefreshing(true);
      try {
        const [threadResult, botResult, statusResult] = await Promise.allSettled([
          invoke<ThreadSummary[]>('thread_list'),
          invoke<BotSummary[]>('bot_list'),
          invoke<CloudStatus>('cloud_status'),
        ]);
        if (threadResult.status === 'fulfilled') {
          const list = Array.isArray(threadResult.value) ? threadResult.value : [];
          setThreads(list);
          const wanted = selected.current;
          if (wanted) {
            setActiveThreadId(wanted);
            void loadThread(wanted);
          } else {
            setActiveThreadId(null);
            setActiveThread(null);
          }
        }
        if (botResult.status === 'fulfilled') {
          setBots(Array.isArray(botResult.value) ? botResult.value : []);
        }
        if (statusResult.status === 'fulfilled') {
          setStatus(statusResult.value ?? null);
        }
        const firstError =
          threadResult.status === 'rejected'
            ? errorText(threadResult.reason, 'Could not load cloud tasks.')
            : null;
        setError(firstError);
      } finally {
        setLoading(false);
        setRefreshing(false);
      }
    },
    [loadThread],
  );

  useEffect(() => {
    const timer = window.setTimeout(() => void loadAll(), 0);
    let disposed = false;
    let off: (() => void) | null = null;
    const poll = window.setInterval(() => {
      if (document.visibilityState === 'hidden') return;
      void invoke<ThreadSummary[]>('thread_list')
        .then((rows) => setThreads(Array.isArray(rows) ? rows : []))
        .catch(() => undefined);
      void invoke<CloudStatus>('cloud_status')
        .then((next) => setStatus(next ?? null))
        .catch(() => undefined);
      if (selected.current) void loadThread(selected.current, true);
    }, 5000);
    void listen<RunEvent>('run.event', () => {
      if (selected.current) void loadThread(selected.current, true);
      void invoke<ThreadSummary[]>('thread_list')
        .then((rows) => {
          const list = Array.isArray(rows) ? rows : [];
          setThreads(list);
          if (!selected.current) markCloudSeen(list);
          window.dispatchEvent(
            new Event(selected.current ? 'haru:cloud-activity' : 'haru:cloud-seen'),
          );
        })
        .catch(() => undefined);
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else off = unlisten;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      window.clearInterval(poll);
      off?.();
    };
  }, [loadAll, loadThread]);

  // While the Cloud task list is visible, mark everything as seen so the rail
  // badge clears; tasks that update later while a thread is open re-arm it.
  useEffect(() => {
    if (activeThreadId || threads.length === 0) return;
    markCloudSeen(threads);
    window.dispatchEvent(new Event('haru:cloud-seen'));
  }, [activeThreadId, threads]);

  const botsById = useMemo(() => new Map(bots.map((bot) => [bot.id, bot])), [bots]);
  const botName = useCallback(
    (id: string | null | undefined) => {
      if (!id) return 'Crew';
      return botsById.get(id)?.name?.trim() || id;
    },
    [botsById],
  );

  const activeCount = useMemo(() => threads.filter((thread) => isActive(thread.status)).length, [threads]);
  const completedCount = useMemo(
    () => threads.filter((thread) => statusTone(thread.status) === 'success').length,
    [threads],
  );
  const failedCount = useMemo(
    () => threads.filter((thread) => statusTone(thread.status) === 'error').length,
    [threads],
  );

  const usageCards = [
    { label: 'Cloud tasks', value: status?.counts?.threads ?? threads.length },
    { label: 'Active', value: activeCount },
    { label: 'Runs', value: status?.counts?.runs ?? '—' },
    { label: 'Completed', value: completedCount },
    { label: 'Failed', value: failedCount },
    { label: 'Crew members', value: status?.counts?.bots ?? bots.length },
    { label: 'Pending approvals', value: status?.counts?.pendingApprovals ?? 0 },
  ];

  const selectThread = (id: string) => {
    if (selected.current === id) return;
    selected.current = id;
    setActiveThreadId(id);
    setActiveThread(null);
    setError(null);
    void loadThread(id);
  };

  const closeDetail = () => {
    selected.current = null;
    setActiveThreadId(null);
    setActiveThread(null);
    setLoadingThread(false);
    setError(null);
  };

  const openCreate = () => {
    setDraftTitle('');
    setDraftPrompt('');
    setDraftBotId(bots[0]?.id ?? '');
    setCreateOpen(true);
  };

  const createTask = async () => {
    const prompt = draftPrompt.trim();
    const title = draftTitle.trim() || prompt.slice(0, 80) || 'New cloud task';
    if (!prompt && !draftTitle.trim()) {
      toast.error('Describe what the cloud task should do.');
      return;
    }
    if (creating) return;
    setCreating(true);
    try {
      const created = await invoke<ThreadSummary>('thread_create', {
        input: {
          title,
          botId: draftBotId || undefined,
          executor: 'cloud',
        },
      });
      if (prompt) {
        await invoke('thread_message_send', {
          threadId: created.id,
          content: prompt,
          botId: draftBotId || undefined,
        });
      }
      toast.success('Cloud task started', { description: title });
      setCreateOpen(false);
      selected.current = created.id;
      setActiveThreadId(created.id);
      await loadAll();
      await loadThread(created.id);
    } catch (cause) {
      toast.error('Could not start cloud task', { description: errorText(cause, 'Request failed.') });
    } finally {
      setCreating(false);
    }
  };

  const continueWork = async () => {
    const content = reply.trim();
    if (!content || sending || !activeThreadId) return;
    setSending(true);
    try {
      await invoke('thread_message_send', {
        threadId: activeThreadId,
        content,
        botId: activeThread?.thread.bot_id ?? undefined,
      });
      setReply('');
      await loadThread(activeThreadId, true);
      const rows = await invoke<ThreadSummary[]>('thread_list');
      setThreads(Array.isArray(rows) ? rows : []);
    } catch (cause) {
      toast.error('Could not continue the task', {
        description: errorText(cause, 'Request failed.'),
      });
    } finally {
      setSending(false);
    }
  };

  const cancelRun = async (runId: string) => {
    try {
      await invoke('run_cancel', { runId });
      if (activeThreadId) await loadThread(activeThreadId, true);
    } catch (cause) {
      toast.error('Could not stop the run', { description: errorText(cause, 'Request failed.') });
    }
  };

  const decideApproval = async (id: string, decision: 'approved' | 'denied') => {
    try {
      await invoke('approval_decide', { approvalId: id, decision });
      if (activeThreadId) await loadThread(activeThreadId, true);
    } catch (cause) {
      toast.error('Could not record the decision', {
        description: errorText(cause, 'Request failed.'),
      });
    }
  };

  const activeRun = activeThread?.runs.find((run) => isActive(run.status)) ?? null;
  const pendingApprovals = (activeThread?.approvals ?? []).filter(
    (approval) => (approval.status ?? '').toLowerCase() === 'pending',
  );
  const threadUsage = useMemo(() => {
    const runs = activeThread?.runs ?? [];
    const turns = runs.reduce((sum, run) => sum + (run.turns_used ?? 0), 0);
    const cost = runs.reduce((sum, run) => sum + (run.cost_usd ?? 0), 0);
    return { runs: runs.length, turns, cost };
  }, [activeThread]);
  const detailThread =
    activeThread?.thread ?? threads.find((thread) => thread.id === activeThreadId) ?? null;
  const detailRuns = useMemo(
    () =>
      [...(activeThread?.runs ?? [])].sort((a, b) => {
        const left = Date.parse(a.created_at ?? a.started_at ?? '') || 0;
        const right = Date.parse(b.created_at ?? b.started_at ?? '') || 0;
        return right - left;
      }),
    [activeThread],
  );
  const latestSummary = useMemo(() => {
    const list = activeThread?.messages ?? [];
    for (let i = list.length - 1; i >= 0; i -= 1) {
      const parts = list[i].parts;
      const summary =
        parts && typeof parts === 'object'
          ? (parts as Record<string, unknown>).summary
          : null;
      if (summary && typeof summary === 'object') {
        return summary as {
          title?: string;
          summary?: string;
          status?: string;
          files_changed?: number;
          insertions?: number;
          deletions?: number;
          verification?: { status?: string; command?: string | null } | null;
          checkpoint?: string | null;
          turns?: number;
          crew?: string | null;
        };
      }
    }
    return null;
  }, [activeThread]);

  return (
    <div className="haru-cloud-page">
      <header className="haru-cloud-head">
        <div className="haru-cloud-heading">
          <span className="haru-cloud-mark" aria-hidden="true">
            <PhosphorIcon icon={CloudIcon} size={18} strokeWidth={1.7} color="currentColor" />
          </span>
          <div>
            <h1>Cloud</h1>
            <p>Run tasks in Aleph Cloud and continue any work from here.</p>
          </div>
        </div>
        <div className="haru-cloud-head-actions">
          <button
            type="button"
            className="haru-cloud-icon-btn"
            aria-label="Refresh cloud tasks"
            title="Refresh"
            disabled={refreshing}
            onClick={() => void loadAll(true)}
          >
            <PhosphorIcon
              icon={ArrowClockwiseIcon}
              size={15}
              strokeWidth={1.8}
              color="currentColor"
              className={refreshing ? 'haru-cloud-spin' : undefined}
            />
          </button>
          <button type="button" className="haru-cloud-primary" onClick={openCreate}>
            <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={2} color="currentColor" />
            New task
          </button>
        </div>
      </header>

      {error ? (
        <div className="haru-cloud-error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
          <span>{error}</span>
          <button type="button" onClick={() => void loadAll(true)}>
            Retry
          </button>
        </div>
      ) : null}

      <section className="haru-cloud-usage" aria-label="Cloud usage">
        {usageCards.map((card) => (
          <div key={card.label} className="haru-cloud-usage-card">
            <span>{card.label}</span>
            <strong>{card.value}</strong>
          </div>
        ))}
      </section>

      {!activeThreadId ? (
        <section className="haru-cloud-list-card" aria-label="Cloud tasks">
          <div className="haru-cloud-list-head">
            <div>
              <h2>Tasks</h2>
              <p>
                {status?.org?.name
                  ? `${status.org.name} · ${threads.length} tasks`
                  : `${threads.length} tasks`}
              </p>
            </div>
            <span className="haru-cloud-list-count">{threads.length}</span>
          </div>
          {loading ? (
            <div className="haru-cloud-skeletons" role="status" aria-label="Loading cloud tasks">
              <span />
              <span />
              <span />
            </div>
          ) : threads.length === 0 ? (
            <div className="haru-cloud-empty">
              <PhosphorIcon icon={CloudIcon} size={24} strokeWidth={1.5} color="currentColor" />
              <strong>No cloud tasks yet</strong>
              <span>Start a task with + and it will run in Aleph Cloud.</span>
              <button type="button" className="haru-cloud-primary" onClick={openCreate}>
                <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={2} color="currentColor" />
                New task
              </button>
            </div>
          ) : (
            <ul className="haru-cloud-list" aria-label="Cloud task list">
              {threads.map((thread) => {
                const tone = statusTone(thread.status);
                const running = isActive(thread.status);
                return (
                  <li key={thread.id} className="haru-cloud-list-item">
                    <button
                      type="button"
                      className="haru-cloud-list-row"
                      aria-label={`Open ${thread.title || 'Untitled task'}`}
                      onClick={() => selectThread(thread.id)}
                    >
                      <span className="haru-cloud-list-icon" aria-hidden="true">
                        <PhosphorIcon
                          icon={running ? CircleNotchIcon : ChatCircleDotsIcon}
                          size={15}
                          strokeWidth={1.8}
                          color="currentColor"
                          className={running ? 'haru-cloud-spin' : undefined}
                        />
                      </span>
                      <span className="haru-cloud-list-main">
                        <span className="haru-cloud-list-title">
                          {thread.title || 'Untitled task'}
                        </span>
                        <span className="haru-cloud-list-sub">
                          {thread.repo_full_name || thread.mode || 'Cloud task'}
                        </span>
                      </span>
                      <span className="haru-cloud-list-agent">
                        <PhosphorIcon icon={RobotIcon} size={13} strokeWidth={1.7} color="currentColor" />
                        {botName(thread.bot_id)}
                      </span>
                      <span className="haru-cloud-badge" data-tone={tone}>
                        {statusLabel(thread.status)}
                      </span>
                      <span className="haru-cloud-list-when">
                        {formatWhen(thread.last_activity_at ?? thread.updated_at)}
                      </span>
                      <span className="haru-cloud-list-arrow" aria-hidden="true">
                        <PhosphorIcon icon={ArrowRightIcon} size={14} strokeWidth={1.8} color="currentColor" />
                      </span>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      ) : (
        <div className="haru-cloud-detail-view" aria-label="Cloud task detail">
          <header className="haru-cloud-detail-topbar">
            <div className="haru-cloud-detail-topbar-left">
              <button
                type="button"
                className="haru-cloud-back"
                aria-label="Back to cloud tasks"
                onClick={closeDetail}
              >
                <PhosphorIcon icon={ArrowLeftIcon} size={14} strokeWidth={1.8} color="currentColor" />
                <span>Back</span>
              </button>
              <div className="haru-cloud-detail-crumbs">
                <span className="haru-cloud-crumb-title" title={detailThread?.title}>
                  {detailThread?.title || 'Cloud task'}
                </span>
                {detailThread ? (
                  <span
                    className="haru-cloud-badge"
                    data-tone={statusTone(detailThread.status)}
                  >
                    {statusLabel(detailThread.status)}
                  </span>
                ) : null}
              </div>
            </div>
            <div className="haru-cloud-detail-actions">
              {activeRun ? (
                <button
                  type="button"
                  className="haru-cloud-stop"
                  onClick={() => void cancelRun(activeRun.id)}
                >
                  <PhosphorIcon icon={ProhibitIcon} size={13} strokeWidth={1.8} color="currentColor" />
                  Stop run
                </button>
              ) : null}
              <button
                type="button"
                className="haru-cloud-icon-btn"
                aria-label="Refresh task"
                title="Refresh task"
                disabled={loadingThread}
                onClick={() => void loadThread(activeThreadId)}
              >
                <PhosphorIcon
                  icon={ArrowClockwiseIcon}
                  size={15}
                  strokeWidth={1.8}
                  color="currentColor"
                  className={loadingThread ? 'haru-cloud-spin' : undefined}
                />
              </button>
            </div>
          </header>

          <div className="haru-cloud-detail-scroll">
            {loadingThread && !activeThread ? (
              <div className="haru-cloud-detail-empty" role="status">
                <PhosphorIcon icon={CircleNotchIcon} size={20} strokeWidth={1.8} color="currentColor" className="haru-cloud-spin" />
                <span>Loading task…</span>
              </div>
            ) : activeThread ? (
              <>
                <section className="haru-cloud-detail-hero" aria-label="Task overview">
                  <div className="haru-cloud-detail-hero-main">
                    <span className="haru-cloud-detail-kicker">Cloud task</span>
                    <h1 className="haru-cloud-detail-hero-title">
                      {activeThread.thread.title || 'Untitled task'}
                    </h1>
                    <div className="haru-cloud-detail-byline">
                      <span className="haru-cloud-detail-agent">
                        <PhosphorIcon icon={RobotIcon} size={13} strokeWidth={1.7} color="currentColor" />
                        {botName(activeThread.thread.bot_id)}
                      </span>
                      <span>{activeThread.thread.repo_full_name || activeThread.thread.mode || 'Cloud task'}</span>
                      <span>Updated {formatWhen(activeThread.thread.last_activity_at ?? activeThread.thread.updated_at)}</span>
                    </div>
                  </div>
                  <dl className="haru-cloud-detail-stats">
                    <div>
                      <dt>Runs</dt>
                      <dd>{threadUsage.runs}</dd>
                    </div>
                    <div>
                      <dt>Turns</dt>
                      <dd>{threadUsage.turns}</dd>
                    </div>
                    <div>
                      <dt>Cost</dt>
                      <dd>{formatCost(threadUsage.cost)}</dd>
                    </div>
                    <div>
                      <dt>Active run</dt>
                      <dd>{activeRun ? statusLabel(activeRun.status) : '—'}</dd>
                    </div>
                  </dl>
                </section>

                <div className="haru-cloud-detail-layout">
                  <main className="haru-cloud-detail-main">
                    <section className="haru-cloud-panel" aria-label="Task conversation">
                      <header className="haru-cloud-panel-head">
                        <h2>Conversation</h2>
                        <span>{activeThread.messages.length} messages</span>
                      </header>
                      <div className="haru-cloud-messages" role="log" aria-label="Task conversation">
                        {activeThread.messages.length === 0 ? (
                          <div className="haru-cloud-detail-empty">
                            <PhosphorIcon icon={ChatCircleDotsIcon} size={20} strokeWidth={1.5} color="currentColor" />
                            <span>No messages yet. Continue this task below.</span>
                          </div>
                        ) : (
                          activeThread.messages.map((message) => {
                            const own = message.role === 'user';
                            return (
                              <article
                                key={message.id}
                                className={`haru-cloud-message${own ? ' is-own' : ''}`}
                                data-role={own ? 'user' : 'assistant'}
                              >
                                <div className="haru-cloud-message-head">
                                  <span className="haru-cloud-message-role">
                                    {own ? 'You' : botName(activeThread.thread.bot_id)}
                                  </span>
                                  <time className="haru-cloud-message-time">
                                    {formatWhen(message.created_at)}
                                  </time>
                                </div>
                                <div className="haru-cloud-message-body">
                                  {own ? (
                                    <p>{message.content}</p>
                                  ) : (
                                    <Markdown variant="chat">{message.content}</Markdown>
                                  )}
                                </div>
                              </article>
                            );
                          })
                        )}
                      </div>
                      {pendingApprovals.length > 0 ? (
                        <div className="haru-cloud-approvals">
                          {pendingApprovals.map((approval) => (
                            <div key={approval.id} className="haru-cloud-approval">
                              <span>Approval needed · {approval.kind}</span>
                              <div>
                                <button type="button" onClick={() => void decideApproval(approval.id, 'approved')}>
                                  <PhosphorIcon icon={CheckCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
                                  Approve
                                </button>
                                <button type="button" onClick={() => void decideApproval(approval.id, 'denied')}>
                                  <PhosphorIcon icon={XIcon} size={13} strokeWidth={2} color="currentColor" />
                                  Deny
                                </button>
                              </div>
                            </div>
                          ))}
                        </div>
                      ) : null}
                      <form
                        className="haru-cloud-composer"
                        onSubmit={(event) => {
                          event.preventDefault();
                          void continueWork();
                        }}
                      >
                        <textarea
                          aria-label="Continue this cloud task"
                          placeholder="Continue this task in the cloud…"
                          rows={2}
                          value={reply}
                          onChange={(event) => setReply(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                              event.preventDefault();
                              void continueWork();
                            }
                          }}
                        />
                        <button type="submit" disabled={sending || !reply.trim()} aria-label="Send message">
                          <PhosphorIcon
                            icon={sending ? CircleNotchIcon : PaperPlaneRightIcon}
                            size={15}
                            strokeWidth={1.9}
                            color="currentColor"
                            className={sending ? 'haru-cloud-spin' : undefined}
                          />
                        </button>
                      </form>
                    </section>
                  </main>

                  <aside className="haru-cloud-detail-side">
                    {latestSummary ? (
                      <section className="haru-cloud-panel" aria-label="Task summary">
                        <header className="haru-cloud-panel-head">
                          <h2>Summary</h2>
                          <span
                            className="haru-cloud-badge"
                            data-tone={statusTone(latestSummary.status ?? 'completed')}
                          >
                            {statusLabel(latestSummary.status ?? 'completed')}
                          </span>
                        </header>
                        <div className="haru-cloud-summary">
                          <strong>
                            {latestSummary.title || activeThread.thread.title || 'Task summary'}
                          </strong>
                          {latestSummary.summary ? (
                            <p>{latestSummary.summary}</p>
                          ) : null}
                          <dl className="haru-cloud-detail-facts">
                            <div>
                              <dt>Changes</dt>
                              <dd>
                                {latestSummary.files_changed
                                  ? `${latestSummary.files_changed} file${
                                      latestSummary.files_changed === 1 ? '' : 's'
                                    }${
                                      latestSummary.insertions || latestSummary.deletions
                                        ? ` (+${latestSummary.insertions ?? 0} / -${latestSummary.deletions ?? 0})`
                                        : ''
                                    }`
                                  : 'No file changes'}
                              </dd>
                            </div>
                            {latestSummary.verification ? (
                              <div>
                                <dt>Verification</dt>
                                <dd>{latestSummary.verification.status || 'recorded'}</dd>
                              </div>
                            ) : null}
                            {latestSummary.checkpoint ? (
                              <div>
                                <dt>Checkpoint</dt>
                                <dd className="haru-cloud-fact-mono">
                                  {String(latestSummary.checkpoint).slice(0, 12)}
                                </dd>
                              </div>
                            ) : null}
                            {typeof latestSummary.turns === 'number' ? (
                              <div>
                                <dt>Turns</dt>
                                <dd>{latestSummary.turns}</dd>
                              </div>
                            ) : null}
                          </dl>
                        </div>
                      </section>
                    ) : null}

                    <section className="haru-cloud-panel" aria-label="Task runs">
                      <header className="haru-cloud-panel-head">
                        <h2>Runs</h2>
                        <span>{detailRuns.length}</span>
                      </header>
                      {detailRuns.length === 0 ? (
                        <p className="haru-cloud-side-empty">No runs recorded yet.</p>
                      ) : (
                        <ul className="haru-cloud-run-list">
                          {detailRuns.map((run) => (
                            <li key={run.id} className="haru-cloud-run-row">
                              <div className="haru-cloud-run-head">
                                <span className="haru-cloud-badge" data-tone={statusTone(run.status)}>
                                  {statusLabel(run.status)}
                                </span>
                                <span className="haru-cloud-run-time">
                                  {formatWhen(run.started_at ?? run.created_at)}
                                </span>
                              </div>
                              <div className="haru-cloud-run-meta">
                                <span>{run.turns_used ?? 0} turns</span>
                                <span>{formatCost(run.cost_usd)}</span>
                                {run.executor ? <span>{run.executor}</span> : null}
                              </div>
                              {run.error ? <p className="haru-cloud-run-error">{run.error}</p> : null}
                            </li>
                          ))}
                        </ul>
                      )}
                    </section>

                    <section className="haru-cloud-panel" aria-label="Task details">
                      <header className="haru-cloud-panel-head">
                        <h2>Details</h2>
                      </header>
                      <dl className="haru-cloud-detail-facts">
                        <div>
                          <dt>Agent</dt>
                          <dd>{botName(activeThread.thread.bot_id)}</dd>
                        </div>
                        <div>
                          <dt>Repository</dt>
                          <dd>{activeThread.thread.repo_full_name || '—'}</dd>
                        </div>
                        <div>
                          <dt>Mode</dt>
                          <dd>{activeThread.thread.mode || 'Cloud task'}</dd>
                        </div>
                        <div>
                          <dt>Executor</dt>
                          <dd>{activeThread.thread.executor || 'cloud'}</dd>
                        </div>
                        <div>
                          <dt>Updated</dt>
                          <dd>{formatWhen(activeThread.thread.last_activity_at ?? activeThread.thread.updated_at)}</dd>
                        </div>
                        <div>
                          <dt>Task ID</dt>
                          <dd className="haru-cloud-fact-mono">{activeThread.thread.id}</dd>
                        </div>
                      </dl>
                    </section>
                  </aside>
                </div>
              </>
            ) : (
              <div className="haru-cloud-detail-empty">
                <PhosphorIcon icon={WarningCircleIcon} size={22} strokeWidth={1.6} color="currentColor" />
                <strong>Could not load this task</strong>
                <span>{error || 'The cloud task is unavailable right now.'}</span>
                <button type="button" className="haru-cloud-btn" onClick={() => void loadThread(activeThreadId)}>
                  Retry
                </button>
              </div>
            )}
          </div>
        </div>
      )}

      <Modal
        open={createOpen}
        onClose={() => {
          if (!creating) setCreateOpen(false);
        }}
        title="New cloud task"
        ariaLabel="New cloud task"
        size="md"
      >
        <form
          className="haru-cloud-form"
          onSubmit={(event) => {
            event.preventDefault();
            void createTask();
          }}
        >
          <label>
            <span>Title</span>
            <input
              type="text"
              placeholder="Optional short title"
              value={draftTitle}
              disabled={creating}
              onChange={(event) => setDraftTitle(event.target.value)}
            />
          </label>
          <label>
            <span>What should run in the cloud?</span>
            <textarea
              rows={4}
              placeholder="Describe the task for your Crew member…"
              value={draftPrompt}
              disabled={creating}
              onChange={(event) => setDraftPrompt(event.target.value)}
            />
          </label>
          <label>
            <span>Crew member</span>
            <select
              value={draftBotId}
              disabled={creating || bots.length === 0}
              onChange={(event) => setDraftBotId(event.target.value)}
            >
              {bots.length === 0 ? <option value="">Default Crew</option> : null}
              {bots.map((bot) => (
                <option key={bot.id} value={bot.id}>
                  {bot.name || bot.id}
                </option>
              ))}
            </select>
          </label>
          <div className="haru-cloud-form-actions">
            <button
              type="button"
              className="haru-cloud-btn"
              disabled={creating}
              onClick={() => setCreateOpen(false)}
            >
              Cancel
            </button>
            <button type="submit" className="haru-cloud-primary" disabled={creating}>
              {creating ? 'Starting…' : 'Start task'}
            </button>
          </div>
        </form>
      </Modal>
    </div>
  );
}
