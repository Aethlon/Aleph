import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  DatabaseIcon as Database02Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import type { ConversationItem } from '../conversations/useConversations';
import {
  harnessRunItems,
  harnessRunsBackfill,
  harnessThreadRuns,
  withExecutionLedger,
  type DurableRun,
  type ExecutionLedger,
  type ExecutionLedgerEvent,
  type TurnItem,
} from '../../lib/api/runs';
import { listen } from '../../lib/transport';
import { runAge, runDuration, runStatusTone, shortRunId } from './runs';
import './run-activity.css';

function fields(value: unknown): Record<string, unknown> {
  try {
    const parsed: unknown = typeof value === 'string' ? JSON.parse(value) : value;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Older tool previews can be truncated mid-JSON.
  }
  return {};
}

function nonempty(value: unknown): value is string {
  return typeof value === 'string' && !!value.trim();
}

const clock = new Intl.DateTimeFormat(undefined, { timeStyle: 'medium', hourCycle: 'h23' });

export function RunActivity({ items }: { items: TurnItem[] }) {
  return (
    <ol className="haw-run-activity" aria-label="Activity">
      {items.map((item) => {
        const event = fields(item.payload_json);
        const tool = item.item_type === 'tool' ? item.tool_name || item.text : null;
        const args = fields(event.arguments);
        const files = tool ? new Set([
          event.modified_file,
          ...(Array.isArray(event.modified_files) ? event.modified_files : []),
          args.path, args.file, args.file_path, args.target_file, args.relative_path,
        ].filter(nonempty)) : new Set<string>();
        const worker = tool === 'delegate' || tool === 'delegate_task'
          ? fields(event.output).sub_agent_id : null;
        const actor = item.role === 'user' ? 'You'
          : item.role === 'assistant' ? 'Aleph' : item.role || 'Unknown';
        const date = new Date(typeof event.ts === 'number' && event.ts > 0 ? event.ts : item.created_at_ms);
        return (
          <li key={item.id}>
            <div className="haw-run-action">
              <strong>{actor}</strong>{' '}
              <span>{tool || item.text}</span>
              {item.status && <span> · {item.status}</span>}
              {[...files].map((file) => (
                <code key={file} title={file}>{file.split(/[\\/]/).pop() || file}</code>
              ))}
              {nonempty(worker) && (
                <div className="haw-run-branch"><strong>Subagent</strong> {worker}</div>
              )}
            </div>
            <span className="haw-run-when">
              {date.getTime() > 0 && (
                <time dateTime={date.toISOString()} title={date.toLocaleString()}>{clock.format(date)}</time>
              )}
              <span>#{item.seq}</span>
            </span>
          </li>
        );
      })}
    </ol>
  );
}

export interface RunsPanelProps {
  conversation: ConversationItem;
}

/** Rows only render for the conversation that loaded them. */
interface RunListState {
  key: string;
  runs: DurableRun[];
}

/** Items only render for the conversation + run that loaded them. */
interface ItemListState {
  key: string;
  items: TurnItem[];
}

function statusChip(tone: string): React.CSSProperties {
  return {
    color: tone,
    border: '1px solid currentColor',
    borderRadius: 999,
    padding: '1px 6px',
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--haw-fs-xs)',
    lineHeight: 1.4,
  };
}

/** Ledger task states are the kernel's, not the run lifecycle's. */
function taskStatusTone(status: string): string {
  switch (status) {
    case 'accepted':
      return 'var(--success)';
    default:
      return runStatusTone(status);
  }
}

/**
 * Compact, expandable view of the selected run's execution ledger. It renders
 * only the bounded projection (revisions + task rows); the full ledger stays
 * in the project journal.
 */
function ExecutionLedgerView({ ledger }: { ledger: ExecutionLedger }) {
  const failures = ledger.tasks.reduce((total, task) => total + task.failure_count, 0);
  return (
    <details
      className="haw-review-raw"
      style={{
        margin: 0,
        padding: '0.25rem 0.75rem 0.5rem',
        maxHeight: '40%',
        overflowY: 'auto',
        flexShrink: 0,
      }}
    >
      <summary style={{ cursor: 'pointer' }}>
        Execution ledger · {ledger.tasks.length} task{ledger.tasks.length === 1 ? '' : 's'}
        {failures > 0 ? ` · ${failures} failure${failures === 1 ? '' : 's'}` : ''}
      </summary>
      <div className="haw-runs-meta" style={{ margin: '6px 0' }}>
        <span>requirements r{ledger.requirement_revision}</span>
        <span>strategy r{ledger.strategy_revision}</span>
        <span>environment r{ledger.environment_revision}</span>
        <span>evidence r{ledger.evidence_revision}</span>
      </div>
      {ledger.tasks.length === 0 && <div className="haw-review-muted">No tasks recorded.</div>}
      {ledger.tasks.map((task) => (
        <div key={task.id} className="haw-runs-item tool">
          <span>{task.id}</span>
          <span
            className="haw-runs-tool-name"
            title={task.title}
            style={{
              flex: 1,
              minWidth: 0,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {task.title}
          </span>
          <span style={statusChip(taskStatusTone(task.status))}>{task.status}</span>
          <span className="haw-runs-tool-status">{task.evidence_count} evidence</span>
          {task.failure_count > 0 && (
            <span style={{ color: 'var(--error)' }}>{task.failure_count} failed</span>
          )}
        </div>
      ))}
    </details>
  );
}

export default function RunsPanel({ conversation }: RunsPanelProps) {
  const conversationKey = `${conversation.dir}\u0000${conversation.threadId}`;
  const conversationKeyRef = useRef(conversationKey);
  conversationKeyRef.current = conversationKey;

  const [runList, setRunList] = useState<RunListState>({ key: conversationKey, runs: [] });
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [itemList, setItemList] = useState<ItemListState>({ key: '', items: [] });
  const [loading, setLoading] = useState(false);
  const [itemsLoading, setItemsLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const runsRequest = useRef(0);
  const itemsRequest = useRef(0);

  // A keyed projection means a render for a different project/thread can never
  // paint the previous one's rows, even before the reload effect runs.
  const runs = runList.key === conversationKey ? runList.runs : [];
  const selected = runs.find((run) => run.id === selectedId) ?? null;
  const selectedRunId = selected?.id ?? null;
  const itemsKey = `${conversationKey}\u0000${selectedRunId ?? ''}`;
  const items = itemList.key === itemsKey ? itemList.items : [];

  const refresh = useCallback(async () => {
    const key = conversationKey;
    // A late caller from a previous thread (e.g. a backfill finishing after a
    // switch) must not start a request that would outrank the current one.
    if (conversationKeyRef.current !== key) return;
    const request = ++runsRequest.current;
    setLoading(true);
    setError(null);
    try {
      const next = await harnessThreadRuns(conversation.threadId, conversation.dir);
      if (request !== runsRequest.current || conversationKeyRef.current !== key) return;
      setRunList({ key, runs: next });
      setSelectedId((current) =>
        current && next.some((run) => run.id === current) ? current : next[0]?.id ?? null,
      );
    } catch (e) {
      if (request === runsRequest.current && conversationKeyRef.current === key) {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      if (request === runsRequest.current && conversationKeyRef.current === key) {
        setLoading(false);
      }
    }
  }, [conversation.dir, conversation.threadId, conversationKey]);

  // Switching project or thread drops the visible projection and invalidates
  // both in-flight reads before the next load starts.
  useEffect(() => {
    runsRequest.current += 1;
    itemsRequest.current += 1;
    setRunList({ key: conversationKey, runs: [] });
    setSelectedId(null);
    setItemList({ key: '', items: [] });
    setLoading(false);
    setBusy(false);
    setNote(null);
    setError(null);
    void refresh();
  }, [conversationKey, refresh]);

  useEffect(() => {
    const key = itemsKey;
    if (!selectedRunId) {
      setItemList({ key, items: [] });
      setItemsLoading(false);
      return;
    }
    const request = ++itemsRequest.current;
    setItemsLoading(true);
    setError(null);
    void harnessRunItems(selectedRunId)
      .then((next) => {
        if (request !== itemsRequest.current) return;
        setItemList({ key, items: next });
      })
      .catch((e) => {
        if (request === itemsRequest.current) {
          setError(e instanceof Error ? e.message : String(e));
        }
      })
      .finally(() => {
        if (request === itemsRequest.current) setItemsLoading(false);
      });
  }, [itemsKey, selectedRunId, selected?.item_count, selected?.updated_at_ms]);

  // Live ledger updates arrive on the existing session event channel. The
  // payload already carries the projection, so patch the named run in place:
  // no refetch, no backfill, and an event for another thread matches nothing.
  useEffect(() => {
    let disposed = false;
    let off: (() => void) | null = null;
    void listen<ExecutionLedgerEvent>('session.execution_ledger', (event) => {
      const key = conversationKeyRef.current;
      setRunList((current) => {
        if (current.key !== key) return current;
        const runs = withExecutionLedger(current.runs, event);
        return runs === current.runs ? current : { key, runs };
      });
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else off = unlisten;
      })
      .catch(() => {
        // No Tauri event bus (web dev / tests): the ledger still renders from
        // the run projection loaded above.
      });
    return () => {
      disposed = true;
      off?.();
    };
  }, []);

  const backfill = async () => {
    const key = conversationKey;
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      const report = await harnessRunsBackfill(conversation.dir);
      if (conversationKeyRef.current !== key) return;
      setNote(`Backfilled ${report.runs} runs and ${report.items} items.`);
      await refresh();
    } catch (e) {
      if (conversationKeyRef.current === key) {
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      if (conversationKeyRef.current === key) setBusy(false);
    }
  };

  return (
    <div className="haw-runs haw-activity-panel">
      <aside className="haw-runs-list" aria-label="Durable runs">
        <header className="haw-runs-list-head">
          <span>
            Runs <span className="haw-runs-count">{runs.length}</span>
          </span>
          <span className="haw-runs-head-actions">
            <button
              type="button"
              className="haw-icon-btn"
              title="Refresh runs"
              onClick={() => void refresh()}
              disabled={loading}
            >
              <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
            <button
              type="button"
              className="haw-icon-btn"
              title="Backfill runs from durable events"
              onClick={() => void backfill()}
              disabled={busy}
            >
              <PhosphorIcon icon={Database02Icon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
          </span>
        </header>

        {error && <div className="haw-runs-error">{error}</div>}
        {note && <div className="haw-runs-note">{note}</div>}

        {loading && runs.length === 0 && <div className="haw-review-muted">Loading runs…</div>}
        {!loading && runs.length === 0 && (
          <div className="haw-review-muted">
            No durable runs for this thread yet. Finish a run or press backfill.
          </div>
        )}

        {runs.map((run) => (
          <button
            key={run.id}
            type="button"
            className={`haw-runs-row${run.id === selectedId ? ' haw-selected' : ''}`}
            aria-pressed={run.id === selectedId}
            onClick={() => setSelectedId(run.id)}
          >
            <span className="haw-runs-row-top">
              <span className="haw-runs-intent" title={run.intent}>
                {run.intent.trim() || 'Untitled run'}
              </span>
              <span style={statusChip(runStatusTone(run.status))}>{run.status}</span>
            </span>
            <span className="haw-runs-meta">
              <span>{shortRunId(run.id)}</span>
              <span>{run.turns_used} turns</span>
              <span>{run.item_count} items</span>
              <span>{runAge(run.started_at_ms)}</span>
            </span>
          </button>
        ))}
      </aside>

      <section className="haw-runs-detail" aria-label="Run turn items">
        {!selected && <div className="haw-review-muted">Select a run to inspect its turn items.</div>}
        {selected && (
          <>
            <header className="haw-runs-detail-head">
              <div className="haw-runs-detail-title haw-activity-title">
                <strong>Activity</strong>
                <span title={selected.intent}>{selected.intent.trim() || 'Untitled run'}</span>
                {itemList.key === itemsKey && <small>{items.length} event{items.length === 1 ? '' : 's'}</small>}
              </div>
              <div className="haw-runs-meta">
                <span style={statusChip(runStatusTone(selected.status))}>{selected.status}</span>
                <span>{shortRunId(selected.id)}</span>
                <span>{runDuration(selected)}</span>
                <span>{selected.turns_used} turns</span>
                <span>{selected.tokens_used.toLocaleString()} tokens</span>
                {selected.worktree_branch && <span>{selected.worktree_branch}</span>}
              </div>
              {selected.summary && <p className="haw-runs-summary">{selected.summary}</p>}
              {selected.error && <p className="haw-runs-error">{selected.error}</p>}
            </header>

            {selected.execution_ledger && (
              <ExecutionLedgerView key={selected.id} ledger={selected.execution_ledger} />
            )}

            <div className="haw-runs-items">
              {itemsLoading && <div className="haw-review-muted">Loading items…</div>}
              {!itemsLoading && items.length === 0 && (
                <div className="haw-review-muted">This run has no projected turn items.</div>
              )}
              {items.length > 0 && <RunActivity items={items} />}
            </div>
          </>
        )}
      </section>
    </div>
  );
}
