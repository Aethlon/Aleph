import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  BookmarkSimpleIcon as Bookmark01Icon,
  BrainIcon,
  FileTextIcon as FileEditIcon,
  GitBranchIcon,
} from '@phosphor-icons/react';
import { Markdown } from '../../components/chat/render-markdown';
import {
  Checkpoint,
  CheckpointActions,
  CheckpointContent,
  CheckpointDescription,
  CheckpointIcon,
  CheckpointTitle,
} from '../../packages/ui/primitives/checkpoint';
import type { ThreadMarker } from '../../lib/api/markers';
import type { ThreadCheckpoint } from '../../lib/api/checkpoints';

export interface ChatCheckpointProps {
  marker: ThreadMarker;
  baseDir: string;
  onRestoreWorkspace?: (checkpoint: ThreadCheckpoint) => void;
  onOpenDiff?: (checkpoint: ThreadCheckpoint) => void;
  workspaceCheckpoint?: ThreadCheckpoint | null;
}

function relative(ms: number): string {
  const seconds = Math.max(1, Math.round((Date.now() - ms) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

function stringValue(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function numericValue(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

/** Markdown artifacts are rendered inside the transcript, not in a side panel. */
function ArtifactBody({ path, baseDir }: { path: string; baseDir: string }) {
  const [content, setContent] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    void invoke<{ content: string } | string>('agent_read_file', {
      sandboxRoot: baseDir,
      path,
    })
      .then((result) => {
        if (!alive) return;
        setContent(typeof result === 'string' ? result : result.content ?? '');
        setError(null);
      })
      .catch((e) => {
        if (!alive) return;
        setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      alive = false;
    };
  }, [baseDir, path]);

  if (error) {
    return <p className="haru-artifact-error">{error}</p>;
  }
  if (content === null) {
    return <p className="haru-artifact-loading">Loading artifact…</p>;
  }
  return (
    <div className="haru-artifact-markdown haw-checkpoint-markdown">
      <Markdown variant="chat" baseDir={baseDir}>{content}</Markdown>
    </div>
  );
}

function ArtifactCard({
  marker,
  baseDir,
}: {
  marker: ThreadMarker;
  baseDir: string;
}) {
  const [open, setOpen] = useState(true);
  const path = stringValue(marker.payload.path);
  const title = stringValue(marker.payload.title) || path.split(/[/\\]/).pop() || 'Artifact';
  const kind = stringValue(marker.payload.kind) || 'artifact';
  if (!path) return null;
  return (
    <div className="haru-artifact-card">
      <button
        type="button"
        className="haru-artifact-head"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
      >
        <span className="haru-artifact-icon">
          <PhosphorIcon icon={FileEditIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </span>
        <span className="haru-artifact-title">{title}</span>
        <span className="haru-artifact-kind">{kind}</span>
        <span className="haru-artifact-time">{relative(marker.created_at_ms)}</span>
        <span className={`haw-files-card-chevron${open ? ' is-open' : ''}`} aria-hidden>
          <PhosphorIcon icon={Bookmark01Icon} size={14} strokeWidth={1.8} color="currentColor" />
        </span>
      </button>
      {open && <ArtifactBody path={path} baseDir={baseDir} />}
    </div>
  );
}

export default function ChatCheckpoint({
  marker,
  baseDir,
  onRestoreWorkspace,
  onOpenDiff,
  workspaceCheckpoint,
}: ChatCheckpointProps) {
  const [open, setOpen] = useState(false);

  if (marker.kind === 'artifact') {
    return <ArtifactCard marker={marker} baseDir={baseDir} />;
  }

  if (marker.kind === 'workspace') {
    const checkpoint = workspaceCheckpoint;
    if (!checkpoint) return null;
    return (
      <Checkpoint data-kind="workspace" className="haru-checkpoint-workspace">
        <CheckpointIcon>
          <PhosphorIcon icon={GitBranchIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </CheckpointIcon>
        <CheckpointTitle>Checkpoint</CheckpointTitle>
        <CheckpointDescription>
          {checkpoint.label} · {checkpoint.changed_files} file{checkpoint.changed_files === 1 ? '' : 's'} · {relative(checkpoint.created_at_ms)}
        </CheckpointDescription>
        <CheckpointActions>
          {onOpenDiff && (
            <button type="button" onClick={() => onOpenDiff(checkpoint)}>View changes</button>
          )}
          {onRestoreWorkspace && (
            <button type="button" onClick={() => onRestoreWorkspace(checkpoint)}>Restore</button>
          )}
        </CheckpointActions>
      </Checkpoint>
    );
  }

  const payload = marker.payload;
  if (marker.kind === 'profile') {
    const fromModel = stringValue(payload.from_model);
    const toModel = stringValue(payload.to_model);
    const fromThinking = stringValue(payload.from_thinking);
    const toThinking = stringValue(payload.to_thinking);
    return (
      <Checkpoint data-kind="profile">
        <CheckpointIcon>
          <PhosphorIcon icon={BrainIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </CheckpointIcon>
        <CheckpointTitle>Model checkpoint</CheckpointTitle>
        <CheckpointDescription>
          {fromModel && toModel ? `${fromModel} → ${toModel}` : 'Model updated'}
          {fromThinking !== toThinking ? ` · thinking ${fromThinking || 'off'} → ${toThinking || 'off'}` : ''}
          {' · '}{relative(marker.created_at_ms)}
        </CheckpointDescription>
      </Checkpoint>
    );
  }

  if (marker.kind === 'instructions') {
    const sources = Array.isArray(payload.sources)
      ? payload.sources.filter((source): source is string => typeof source === 'string')
      : [];
    const scope = sources.join(' · ') || stringValue(payload.scope) || stringValue(payload.path) || 'agent instructions';
    return (
      <Checkpoint data-kind="instructions">
        <CheckpointTitle>{sources.length > 0 ? 'Instructions updated' : 'Instructions saved'}</CheckpointTitle>
        <CheckpointDescription>{scope}</CheckpointDescription>
      </Checkpoint>
    );
  }

  if (marker.kind === 'compaction') {
    const before = numericValue(payload.before_tokens);
    const after = numericValue(payload.after_tokens);
    const summary = stringValue(payload.summary);
    return (
      <Checkpoint data-kind="compaction">
        <CheckpointIcon>
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </CheckpointIcon>
        <CheckpointTitle>Context compacted</CheckpointTitle>
        <CheckpointDescription>
          {before > 0 ? `${before.toLocaleString()} → ${after.toLocaleString()} tokens` : 'Older turns summarized'}
          {' · '}{relative(marker.created_at_ms)}
        </CheckpointDescription>
        {summary && (
          <CheckpointActions>
            <button type="button" onClick={() => setOpen((value) => !value)}>
              {open ? 'Hide summary' : 'View summary'}
            </button>
          </CheckpointActions>
        )}
        {open && summary && (
          <CheckpointContent>
            <Markdown variant="chat" baseDir={baseDir}>{summary}</Markdown>
          </CheckpointContent>
        )}
      </Checkpoint>
    );
  }

  return null;
}
