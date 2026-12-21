import {
  useId,
  useMemo,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import {
  CheckCircleIcon,
  ClockIcon,
  PauseCircleIcon,
  WarningCircleIcon,
  XCircleIcon,
} from '@phosphor-icons/react';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceLine,
} from '../../../packages/ui/primitives/trace';
import ProgressDots from '../../../components/agentic/ProgressDots';
import { useAgentRunStore } from '../../../store/agentRunStore';
import { useAgentWindowStore } from '../../agentStore';
import {
  type SupervisionBoard,
  type SupervisionMessage,
} from '../../../lib/api/supervision';
import {
  getSupervisionBoardSnapshot,
  subscribeSupervisionBoard,
} from '../../supervision/boardFeed';
import {
  combineDelegationSummaries,
  expandDelegationTools,
  matchLiveRun,
  resolveDelegateStatus,
  summarizeDelegation,
  summarizeSwarmCounts,
  type DelegateToolLike,
  type DelegateWorker,
  type LiveRunLike,
  type SwarmBatchSnapshot,
  type SwarmCounts,
} from '../../../components/ai-elements/delegation';
import type { ThreadTool } from './conversationModel';
import {
  DELEGATION_TABS,
  basename,
  formatWhen,
  isActiveStatus,
  messageKindLabel,
  recentMessages,
  showsOutputText,
  workerTiming,
  type DelegationTab,
  type ResolvedWorker,
} from './delegationDetail';

/**
 * One minimal disclosure for a burst of delegated workers.
 *
 * A swarm can dispatch twenty-plus workers in one turn; drawing a card per
 * call buried the answer. This renders a single quiet line with accurate
 * counts (and an explicit `Swarm` label above the threshold), and opening it
 * lets the reader navigate each worker's progress, details, transcript and
 * results, resolved from the live run store and the supervision board.
 *
 * Batch sources (`swarm_batch` results and `code_mode` outputs carrying the
 * scheduler's snapshot JSON) expand into the same worker rows. When a script
 * printed only `{ status, counts }`, the disclosure shows the accurate
 * aggregate counts and links to the Supervisor board.
 */

function uniqueFiles(files: Array<string | undefined | null>): string[] {
  const out: string[] = [];
  for (const file of files) {
    if (typeof file === 'string' && file.trim() && !out.includes(file)) out.push(file);
  }
  return out;
}

function resolveWorker(
  tool: DelegateToolLike,
  worker: DelegateWorker,
  runs: readonly LiveRunLike[],
  board: SupervisionBoard | null,
): ResolvedWorker {
  const live = matchLiveRun(worker, tool, runs);
  const dispatch = worker.workerId
    ? board?.dispatches.find((entry) => entry.sub_agent_id === worker.workerId)
    : worker.taskId
      ? board?.dispatches.find((entry) => entry.task_id === worker.taskId)
      : undefined;
  const task = board?.tasks.find((entry) => entry.id === (dispatch?.task_id ?? worker.taskId));
  const messages = task
    ? (board?.messages ?? [])
        .filter((message) => message.task_id === task.id)
        .slice()
        .sort((a, b) => (a.created_at_ms ?? 0) - (b.created_at_ms ?? 0))
    : [];
  const { status, label } = resolveDelegateStatus(worker, live, dispatch);
  return {
    worker: worker.role === 'worker' && live?.kind ? { ...worker, role: live.kind } : worker,
    tool,
    status,
    stateLabel: label,
    live,
    dispatch,
    task,
    messages,
    summary: dispatch?.summary || live?.summary || worker.summary || undefined,
    error: dispatch?.error || live?.error || worker.error || undefined,
    changedFiles: uniqueFiles([
      ...(dispatch?.changed_files ?? []),
      ...(live?.modifiedFiles ?? []),
      ...worker.changedFiles,
    ]),
    findings: live?.findings?.length ? live.findings : worker.findings,
  };
}

function DetailRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="haru-delegation-section">
      <h4 className="haru-delegation-section-title">{title}</h4>
      {children}
    </section>
  );
}

function StatusChip({ status }: { status: string }) {
  return (
    <span className="haru-delegation-chip" data-status={status.trim().toLowerCase()}>
      {status}
    </span>
  );
}

function FileChip({
  path,
  onOpenFile,
}: {
  path: string;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const label = basename(path);
  if (!onOpenFile) {
    return (
      <span className="haru-delegation-file" title={path}>
        {label}
      </span>
    );
  }
  return (
    <button
      type="button"
      className="haru-delegation-file"
      title={path}
      onClick={() => onOpenFile(path)}
    >
      {label}
    </button>
  );
}

function MessageRow({ message }: { message: SupervisionMessage }) {
  const when = formatWhen(message.created_at_ms);
  return (
    <div className="haru-delegation-message" data-kind={message.kind}>
      <span className="haru-delegation-message-kind">{messageKindLabel(message.kind)}</span>
      <span className="haru-delegation-message-body" title={when ?? undefined}>
        {message.body}
      </span>
    </div>
  );
}

/** Worker identity plus live state: the always-visible header of the inspector. */
function WorkerStatus({ entry }: { entry: ResolvedWorker }) {
  const active = isActiveStatus(entry.status);
  return (
    <span className="haru-delegation-head-status" data-status={entry.status} role="status">
      {active ? (
        <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)' }} />
      ) : entry.status === 'failed' ? (
        <WarningCircleIcon size={12} weight="bold" aria-hidden />
      ) : entry.status === 'paused' ? (
        <PauseCircleIcon size={12} aria-hidden />
      ) : entry.status === 'cancelled' ? (
        <XCircleIcon size={12} aria-hidden />
      ) : entry.status === 'queued' ? (
        <ClockIcon size={12} aria-hidden />
      ) : (
        <CheckCircleIcon size={12} aria-hidden />
      )}
      <span>{entry.stateLabel}</span>
    </span>
  );
}

function WorkerDetail({
  entry,
  tab,
  onTab,
  onOpenFile,
}: {
  entry: ResolvedWorker;
  tab: DelegationTab;
  onTab: (tab: DelegationTab) => void;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const { worker, live, dispatch, task, messages, summary, error, changedFiles, findings } = entry;
  const tabBaseId = useId();
  const panelId = `${tabBaseId}-panel`;
  const active = isActiveStatus(entry.status);
  const timing = workerTiming(entry);
  const worktree = dispatch?.worktree || task?.worktree || null;
  const showOutput = showsOutputText(entry);
  const activity = recentMessages(messages, 4);
  const turns = typeof live?.turnsUsed === 'number' && live.turnsUsed > 0 ? live.turnsUsed : null;
  const hasNow = Boolean(
    live?.currentTool ||
      live?.currentFile ||
      task?.status ||
      dispatch?.status ||
      timing.duration ||
      turns,
  );
  const hiddenMessages = messages.length - activity.length;
  const resultCount =
    (summary ? 1 : 0) + (error ? 1 : 0) + findings.length + changedFiles.length + (showOutput ? 1 : 0);
  const tabCounts: Record<DelegationTab, number> = {
    progress: 0,
    details: 0,
    transcript: messages.length,
    results: resultCount,
  };

  const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    let next: number | null = null;
    if (event.key === 'ArrowRight') next = (index + 1) % DELEGATION_TABS.length;
    else if (event.key === 'ArrowLeft') next = (index - 1 + DELEGATION_TABS.length) % DELEGATION_TABS.length;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = DELEGATION_TABS.length - 1;
    if (next === null) return;
    event.preventDefault();
    onTab(DELEGATION_TABS[next].id);
    event.currentTarget.parentElement
      ?.querySelectorAll<HTMLButtonElement>('[role="tab"]')
      [next]?.focus();
  };

  return (
    <div className="haru-delegation-detail">
      <header className="haru-delegation-head">
        <div className="haru-delegation-head-main">
          <span className="haru-delegation-head-role">{worker.role}</span>
          {worker.model && (
            <code className="haru-delegation-head-model" title={worker.model}>
              {worker.model}
            </code>
          )}
          <WorkerStatus entry={entry} />
        </div>
        <div className="haru-delegation-head-goal" title={worker.goal}>
          {worker.goal}
        </div>
        {(turns !== null || timing.duration || task?.title) && (
          <div className="haru-delegation-head-meta">
            {turns !== null && (
              <span>
                {turns} {turns === 1 ? 'turn' : 'turns'}
              </span>
            )}
            {timing.duration && <span>{timing.duration}</span>}
            {task?.title && (
              <span className="haru-delegation-head-task" title={task.title}>
                {task.title}
              </span>
            )}
          </div>
        )}
      </header>

      <div className="haru-delegation-tabs" role="tablist" aria-label="Worker detail">
        {DELEGATION_TABS.map((item, index) => {
          const count = tabCounts[item.id];
          return (
            <button
              key={item.id}
              id={`${tabBaseId}-tab-${item.id}`}
              type="button"
              role="tab"
              aria-selected={tab === item.id}
              aria-controls={panelId}
              tabIndex={tab === item.id ? 0 : -1}
              className="haru-delegation-tab"
              onClick={() => onTab(item.id)}
              onKeyDown={(event) => onTabKeyDown(event, index)}
            >
              {item.label}
              {count > 0 && (
                <span className="haru-delegation-tab-count" aria-hidden="true">
                  {count}
                </span>
              )}
            </button>
          );
        })}
      </div>

      <div
        id={panelId}
        className="haru-delegation-panel"
        role="tabpanel"
        aria-labelledby={`${tabBaseId}-tab-${tab}`}
        tabIndex={0}
      >
        {tab === 'progress' && (
          <>
            <Section title="Now">
              {hasNow ? (
                <dl className="haru-delegation-kv">
                  {live?.currentTool && (
                    <DetailRow label="Tool">
                      <code>{live.currentTool}</code>
                    </DetailRow>
                  )}
                  {live?.currentFile && (
                    <DetailRow label="File">
                      <FileChip path={live.currentFile} onOpenFile={onOpenFile} />
                    </DetailRow>
                  )}
                  {turns !== null && <DetailRow label="Turns">{turns}</DetailRow>}
                  {timing.duration && <DetailRow label="Elapsed">{timing.duration}</DetailRow>}
                  {task?.status && (
                    <DetailRow label="Task">
                      <StatusChip status={task.status} />
                    </DetailRow>
                  )}
                  {dispatch?.status && (
                    <DetailRow label="Dispatch">
                      <StatusChip status={dispatch.status} />
                    </DetailRow>
                  )}
                </dl>
              ) : (
                <div className="haru-delegation-empty">
                  {active ? 'No progress recorded yet.' : 'No progress details were recorded.'}
                </div>
              )}
            </Section>
            <Section title="Recent activity">
              {activity.length > 0 ? (
                <>
                  {activity.map((message) => (
                    <MessageRow key={message.id} message={message} />
                  ))}
                  {hiddenMessages > 0 && (
                    <div className="haru-delegation-more">
                      {hiddenMessages} earlier {hiddenMessages === 1 ? 'message' : 'messages'} in
                      Transcript
                    </div>
                  )}
                </>
              ) : (
                <div className="haru-delegation-empty">
                  {active ? 'No worker messages yet.' : 'No worker activity was recorded.'}
                </div>
              )}
            </Section>
          </>
        )}

        {tab === 'details' && (
          <dl className="haru-delegation-kv">
            <DetailRow label="Goal">{worker.goal}</DetailRow>
            <DetailRow label="Tool">
              <code>{worker.toolName}</code>
            </DetailRow>
            {worker.batchKey && (
              <DetailRow label="Batch">
                <code>{worker.batchKey}</code>
              </DetailRow>
            )}
            {worker.itemId && (
              <DetailRow label="Item">
                <code>{worker.itemId}</code>
              </DetailRow>
            )}
            {typeof worker.attempts === 'number' && worker.attempts > 0 && (
              <DetailRow label="Attempts">{worker.attempts}</DetailRow>
            )}
            {worker.workerId && (
              <DetailRow label="Worker">
                <code>{worker.workerId}</code>
              </DetailRow>
            )}
            {dispatch?.id && (
              <DetailRow label="Dispatch">
                <code>{dispatch.id}</code>
              </DetailRow>
            )}
            {worktree && (
              <DetailRow label="Worktree">
                <code title={worktree}>{basename(worktree)}</code>
              </DetailRow>
            )}
            {timing.started && <DetailRow label="Started">{timing.started}</DetailRow>}
            {timing.ended && <DetailRow label="Ended">{timing.ended}</DetailRow>}
          </dl>
        )}

        {tab === 'transcript' && (
          <>
            {messages.length === 0 && (
              <div className="haru-delegation-empty">
                {active ? 'No worker messages yet.' : 'No worker transcript was recorded.'}
              </div>
            )}
            {messages.map((message) => (
              <MessageRow key={message.id} message={message} />
            ))}
          </>
        )}

        {tab === 'results' && (
          <>
            {error && (
              <div className="haru-delegation-error" role="alert">
                <WarningCircleIcon size={12} weight="bold" aria-hidden />
                <span>{error}</span>
              </div>
            )}
            {summary && (
              <Section title="Summary">
                <div className="haru-delegation-summary">{summary}</div>
              </Section>
            )}
            {findings.length > 0 && (
              <Section title="Findings">
                <ul className="haru-delegation-findings">
                  {findings.map((finding, index) => (
                    <li key={`${finding.file ?? finding.type ?? 'finding'}:${index}`}>
                      <span>{finding.description || finding.details || finding.type || 'Finding'}</span>
                      {finding.file && <code title={finding.file}> {basename(finding.file)}</code>}
                    </li>
                  ))}
                </ul>
              </Section>
            )}
            {changedFiles.length > 0 && (
              <Section title="Changed files">
                <div className="haru-delegation-files">
                  {changedFiles.map((file) => (
                    <FileChip key={file} path={file} onOpenFile={onOpenFile} />
                  ))}
                </div>
              </Section>
            )}
            {showOutput && worker.outputText && (
              <Section title="Output">
                <pre className="haru-delegation-output">{worker.outputText}</pre>
              </Section>
            )}
            {!error && !summary && findings.length === 0 && changedFiles.length === 0 && !showOutput && (
              <div className="haru-delegation-empty">
                {active ? 'No results yet.' : 'No results were recorded.'}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}

const COUNT_ROWS: ReadonlyArray<{ key: keyof Omit<SwarmCounts, 'total'>; label: string }> = [
  { key: 'running', label: 'Running' },
  { key: 'queued', label: 'Queued' },
  { key: 'done', label: 'Done' },
  { key: 'failed', label: 'Failed' },
  { key: 'cancelled', label: 'Cancelled' },
];

function BatchCountsDetail({
  batch,
  counts,
}: {
  batch: SwarmBatchSnapshot;
  counts: SwarmCounts;
}) {
  const openWorkspaceTab = useAgentWindowStore((state) => state.openWorkspaceTab);
  return (
    <div className="haru-delegation-detail">
      <dl className="haru-delegation-kv">
        {batch.key && <DetailRow label="Batch"><code>{batch.key}</code></DetailRow>}
        {batch.batchId && <DetailRow label="Batch id"><code>{batch.batchId}</code></DetailRow>}
        {batch.status && <DetailRow label="Status">{batch.status}</DetailRow>}
        {typeof batch.concurrency === 'number' && (
          <DetailRow label="Concurrency">{batch.concurrency}</DetailRow>
        )}
        {COUNT_ROWS.filter((row) => counts[row.key] > 0).map((row) => (
          <DetailRow key={row.key} label={row.label}>{counts[row.key]}</DetailRow>
        ))}
      </dl>
      <div className="haru-delegation-empty">
        This result carried counts only, not per-worker rows. Open Supervisor for the live board.
      </div>
      <div>
        <button
          type="button"
          className="haru-delegation-file"
          onClick={() => openWorkspaceTab('supervisor')}
        >
          Open Supervisor
        </button>
      </div>
    </div>
  );
}

export default function DelegationGroup({
  tools,
  onOpenFile,
}: {
  tools: ThreadTool[];
  /** Project/worktree root; accepted for parity with other transcript rows. */
  baseDir?: string | null;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [tab, setTab] = useState<DelegationTab>('progress');
  const runs = useAgentRunStore((state) => state.runs);
  // Shared, debounced snapshot: 100 supervision notifications coalesce into
  // one reload for every mounted group instead of one reload per group per event.
  const board = useSyncExternalStore(
    subscribeSupervisionBoard,
    getSupervisionBoardSnapshot,
    () => null,
  );

  const expansion = useMemo(() => expandDelegationTools(tools), [tools]);
  const resolved = useMemo<ResolvedWorker[]>(
    () => expansion.entries.map(({ tool, worker }) => resolveWorker(tool, worker, runs, board)),
    [expansion, runs, board],
  );

  const summary = useMemo(() => {
    const rows = resolved.length > 0 ? summarizeDelegationSafe(resolved) : null;
    const counts = expansion.batchCounts ? summarizeSwarmCounts(expansion.batchCounts) : null;
    if (rows && counts) return combineDelegationSummaries(rows, counts);
    return rows ?? counts ?? summarizeDelegation([]);
  }, [resolved, expansion.batchCounts]);

  const selected = resolved.find((entry) => entry.worker.key === selectedKey) ?? resolved[0];
  const active = summary.running > 0 || summary.paused > 0 || summary.queued > 0;
  const totalLabel = `${summary.total} ${summary.total === 1 ? 'worker' : 'workers'}`;
  const verbWithLabel = summary.isSwarm ? `${summary.verb} Swarm` : summary.verb;
  const batch = expansion.batch;

  return (
    <Trace className="haru-tool-trace haru-delegation-group">
      <TraceCollapsible open={expanded} onOpenChange={setExpanded}>
        <TraceCollapsibleTrigger
          className="haru-tool-trigger haru-delegation-trigger"
          aria-label={`${verbWithLabel} ${totalLabel}, ${summary.meta}`}
          title={`${verbWithLabel} ${totalLabel} · ${summary.meta}${batch?.key ? ` · batch ${batch.key}` : ''}`}
        >
          <TraceLine status={summary.failed > 0 ? 'error' : active ? 'running' : undefined}>
            <span className={`haru-tool-verb${active ? ' haru-shimmer' : ''}`}>{summary.verb}</span>
            {summary.isSwarm && <span className="haru-delegation-swarm">Swarm</span>}
            <span className="haru-tool-target">{totalLabel}</span>
            <span className="haru-delegation-state" data-failed={summary.failed > 0 || undefined}>
              {summary.meta}
            </span>
          </TraceLine>
        </TraceCollapsibleTrigger>
        <TraceCollapsibleContent className="haru-delegation-body">
          {resolved.length > 0 && (
            <div className="haru-delegation-list" role="group" aria-label="Workers">
              {resolved.map((entry) => (
                <button
                  key={entry.worker.key}
                  type="button"
                  className="haru-delegation-worker"
                  aria-pressed={selected?.worker.key === entry.worker.key}
                  title={entry.worker.goal}
                  onClick={() => setSelectedKey(entry.worker.key)}
                >
                  <span className="haru-delegation-worker-role">{entry.worker.role}</span>
                  <span className="haru-delegation-worker-goal">{entry.worker.goal}</span>
                  <span className="haru-delegation-worker-state" data-status={entry.status}>
                    {entry.stateLabel}
                  </span>
                </button>
              ))}
            </div>
          )}
          {selected && (
            <WorkerDetail entry={selected} tab={tab} onTab={setTab} onOpenFile={onOpenFile} />
          )}
          {!selected && batch && expansion.batchCounts && (
            <BatchCountsDetail batch={batch} counts={expansion.batchCounts} />
          )}
        </TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  );
}

function summarizeDelegationSafe(entries: ResolvedWorker[]) {
  return summarizeDelegation(entries.map((entry) => entry.status));
}
