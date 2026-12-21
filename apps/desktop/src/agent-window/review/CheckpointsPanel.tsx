import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  GitBranchIcon,
  ArrowCounterClockwiseIcon,
  TrashIcon as Delete02Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import type { ConversationItem } from '../conversations/useConversations';
import {
  defaultCheckpointLabel,
  harnessCheckpointCreate,
  harnessCheckpointDelete,
  harnessCheckpointList,
  harnessCheckpointRestore,
  type ThreadCheckpoint,
} from '../../lib/api/checkpoints';
import './CheckpointsPanel.css';

export interface CheckpointsPanelProps {
  conversation: ConversationItem;
  worktree: string | null;
  onRestored: () => void | Promise<void>;
}

function rel(ms: number): string {
  const seconds = Math.max(1, Math.round((Date.now() - ms) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

function fileCount(n: number): string {
  return `${n} file${n === 1 ? '' : 's'}`;
}

export default function CheckpointsPanel(props: CheckpointsPanelProps) {
  return <ThreadTimeline key={props.conversation.threadId} {...props} />;
}

function ThreadTimeline({
  conversation,
  worktree,
  onRestored,
}: CheckpointsPanelProps) {
  const [items, setItems] = useState<ThreadCheckpoint[]>([]);
  const [label, setLabel] = useState('');
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [undoId, setUndoId] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setItems(await harnessCheckpointList(conversation.threadId));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, [conversation.threadId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const create = async () => {
    if (busy || conversation.running) return;
    setBusy('create');
    setError(null);
    setNote(null);
    try {
      const created = await harnessCheckpointCreate({
        threadId: conversation.threadId,
        projectDir: conversation.dir,
        worktree,
        sessionId: conversation.sessionId,
        label: label.trim() || defaultCheckpointLabel(),
      });
      setLabel('');
      setUndoId(null);
      setNote(`Saved “${created.label}” (${fileCount(created.changed_files)} changed).`);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const restore = async (checkpoint: ThreadCheckpoint) => {
    if (busy) return;
    const shared = !worktree && !checkpoint.worktree;
    const ok = window.confirm(
      `Restore “${checkpoint.label}”?\n\n` +
        'The checkout is rewritten to this snapshot. Files created after it are removed. ' +
        'A safety checkpoint of the current state is saved first, so you can undo this restore.\n\n' +
        'Ignored files (node_modules, build output, .env) and the conversation are untouched.' +
        (shared
          ? '\n\nThis thread has no isolated worktree, so the shared project checkout is affected.'
          : ''),
    );
    if (!ok) return;
    setBusy(checkpoint.id);
    setError(null);
    setNote(null);
    try {
      const result = await harnessCheckpointRestore(checkpoint.id);
      setUndoId(result.pre_restore_checkpoint_id);
      setNote(
        `Restored ${fileCount(result.restored)} and removed ${fileCount(result.removed)}. ` +
          'A safety checkpoint was saved before the restore.',
      );
      await refresh();
      await onRestored();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (checkpoint: ThreadCheckpoint) => {
    if (busy) return;
    const ok = window.confirm(
      `Delete “${checkpoint.label}”?\n\nThe snapshot is detached from its ref; files are not touched.`,
    );
    if (!ok) return;
    setBusy(checkpoint.id);
    setError(null);
    try {
      await harnessCheckpointDelete(checkpoint.id);
      if (undoId === checkpoint.id) setUndoId(null);
      setNote(null);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="haw-review-tab-body haw-ckpt">
      <div className="haw-ckpt-intro">
        <h3 className="haw-ckpt-title">
          <PhosphorIcon icon={GitBranchIcon} size={15} strokeWidth={1.7} color="currentColor" />
          Checkpoints
        </h3>
        <span className="haw-ckpt-count">{items.length}</span>
      </div>

      <div className="haw-ckpt-create">
        <button
          type="button"
          className="haw-icon-btn"
          title="Refresh checkpoints"
          aria-label="Refresh checkpoints"
          onClick={() => void refresh()}
          disabled={loading || !!busy}
        >
          <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
        <input
          value={label}
          placeholder="Label (optional)"
          aria-label="Checkpoint label"
          onChange={(e) => setLabel(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void create();
          }}
        />
        <button
          type="button"
          className="haw-mini-btn haw-primary"
          disabled={conversation.running || !!busy}
          title={conversation.running ? 'Stop the run before snapshotting' : undefined}
          onClick={() => void create()}
        >
          {busy === 'create' ? 'Snapshotting…' : 'Create checkpoint'}
        </button>
      </div>

      {error && (
        <div className="haw-review-empty haw-ckpt-error" role="alert">
          <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.7} color="currentColor" />
          {error}
        </div>
      )}
      {note && <div role="status" className="haw-review-muted haw-ckpt-note">{note}</div>}

      {loading && items.length === 0 && <div className="haw-review-muted">Loading checkpoints…</div>}
      {!loading && items.length === 0 && (
        <div className="haw-review-muted">
          No checkpoints yet. Create one before a risky change, or after a good review pass.
        </div>
      )}

      <ol className="haw-ckpt-timeline" aria-label="Checkpoint history">
        {items.map((checkpoint) => (
          <li key={checkpoint.id} className="haw-ckpt-entry">
            <span className="haw-ckpt-marker" aria-hidden="true">
              {(checkpoint.id === undoId || /^Before restoring ".*"$/.test(checkpoint.label)) && (
                <PhosphorIcon icon={ArrowCounterClockwiseIcon} size={15} strokeWidth={1.7} />
              )}
            </span>
            <div className="haw-ckpt-main">
              <span className="haw-ckpt-label" title={checkpoint.label}>{checkpoint.label}</span>
              <span className="haw-ckpt-meta">
                <time title={new Date(checkpoint.created_at_ms).toLocaleString()}>
                  {rel(checkpoint.created_at_ms)}
                </time>
                {Number.isFinite(checkpoint.changed_files) && ` · ${fileCount(checkpoint.changed_files)} changed`}
                {checkpoint.branch && <span title={checkpoint.branch}> · {checkpoint.branch}</span>}
              </span>
            </div>
            <button
              type="button"
              className="haw-mini-btn"
              disabled={conversation.running || !!busy}
              title={conversation.running ? 'Stop the run before restoring' : `Restore ${checkpoint.label}`}
              onClick={() => void restore(checkpoint)}
            >
              {busy === checkpoint.id ? 'Working…' : checkpoint.id === undoId ? 'Undo' : 'Restore'}
            </button>
            <button
              type="button"
              className="haw-mini-btn haw-danger"
              title={`Delete ${checkpoint.label}`}
              aria-label={`Delete ${checkpoint.label}`}
              disabled={!!busy}
              onClick={() => void remove(checkpoint)}
            >
              <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.7} color="currentColor" />
            </button>
          </li>
        ))}
      </ol>
    </div>
  );
}
