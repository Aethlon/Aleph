import { useEffect, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  GitCommitIcon,
  GitDiffIcon as GitCompareIcon,
} from '@phosphor-icons/react';
import {
  scmFileHistory,
  scmLineHistory,
  scmPreviousRevision,
  type ScmFileHistoryEntry,
} from '../../lib/api/scm';
import { useScmStore } from '../../agent-window/scm/scmStore';
import { openAgentWindow } from '../../lib/windowAgent';
import { useAgentWindowStore } from '../../agent-window/agentStore';

export type GitLensDrawerMode = 'file-history' | 'line-history';

export interface GitLensDrawerRequest {
  repoDir: string;
  filePath: string;
  mode: GitLensDrawerMode;
  startLine?: number;
  endLine?: number;
}

export default function GitLensHistoryDrawer({
  request,
  onClose,
}: {
  request: GitLensDrawerRequest | null;
  onClose: () => void;
}) {
  const [entries, setEntries] = useState<ScmFileHistoryEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const [compareContent, setCompareContent] = useState<{ rev: string; text: string } | null>(null);

  useEffect(() => {
    if (!request) return;
    setLoading(true);
    setError(null);
    setSelectedSha(null);
    setCompareContent(null);

    const p =
      request.mode === 'line-history' && request.startLine
        ? scmLineHistory(
            request.repoDir,
            request.filePath,
            request.startLine,
            request.endLine ?? request.startLine,
          )
        : scmFileHistory(request.repoDir, request.filePath);

    void p
      .then((list) => {
        setEntries(list);
        if (list[0]) setSelectedSha(list[0].sha);
      })
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoading(false));
  }, [request]);

  if (!request) return null;

  const activeEntry = entries.find((e) => e.sha === selectedSha) ?? entries[0];

  const handleOpenCommitInScm = (sha: string) => {
    useScmStore.getState().openCommitInWorkspace(request.repoDir, sha);
    useAgentWindowStore.getState().setView('scm');
    void openAgentWindow();
  };

  const handleCompareRevision = async (sha: string) => {
    try {
      const [rev, text] = await scmPreviousRevision(request.repoDir, request.filePath, `${sha}~1`);
      setCompareContent({ rev, text });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 110,
        background: 'color-mix(in srgb, var(--bg-deep) 65%, transparent)',
        display: 'flex',
        justifyContent: 'flex-end',
      }}
      role="dialog"
      aria-modal="true"
      aria-label="GitLens History"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        style={{
          width: 'min(760px, 92vw)',
          height: '100%',
          background: 'var(--bg-surface)',
          borderLeft: '1px solid var(--border-strong)',
          display: 'flex',
          flexDirection: 'column',
          color: 'var(--text-main)',
        }}
      >
        <div
          style={{
            height: 44,
            padding: '0 14px',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            borderBottom: '1px solid var(--border-subtle)',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
            <PhosphorIcon icon={GitCommitIcon} size={15} strokeWidth={1.7} color="var(--accent)" />
            <strong style={{ fontSize: 13 }}>
              {request.mode === 'line-history'
                ? `Line History (L${request.startLine}${request.endLine && request.endLine !== request.startLine ? `–${request.endLine}` : ''})`
                : 'File History'}
            </strong>
            <span
              style={{
                fontFamily: 'var(--font-mono)',
                fontSize: 11.5,
                color: 'var(--text-dim)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {request.filePath}
            </span>
          </div>
          <button
            type="button"
            className="editor-action-btn"
            onClick={onClose}
            aria-label="Close history"
          >
            <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.7} color="currentColor" />
          </button>
        </div>

        <div style={{ flex: 1, minHeight: 0, display: 'flex' }}>
          {/* Commit List */}
          <div
            style={{
              width: 280,
              borderRight: '1px solid var(--border-subtle)',
              overflowY: 'auto',
              padding: 8,
            }}
          >
            {loading && <div style={{ padding: 12, fontSize: 12, color: 'var(--text-dim)' }}>Loading history…</div>}
            {error && <div style={{ padding: 12, fontSize: 12, color: 'var(--error)' }}>{error}</div>}
            {!loading && entries.length === 0 && (
              <div style={{ padding: 12, fontSize: 12, color: 'var(--text-dim)' }}>No commit history found.</div>
            )}
            {entries.map((entry) => (
              <button
                key={entry.sha}
                type="button"
                onClick={() => {
                  setSelectedSha(entry.sha);
                  setCompareContent(null);
                }}
                style={{
                  width: '100%',
                  textAlign: 'left',
                  padding: '8px 10px',
                  borderRadius: 'var(--radius-input)',
                  border: 'none',
                  background: entry.sha === activeEntry?.sha ? 'var(--bg-active)' : 'transparent',
                  color: 'inherit',
                  cursor: 'pointer',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 3,
                }}
              >
                <div style={{ fontSize: 12.5, fontWeight: 500, color: 'var(--text-main)' }}>
                  {entry.summary}
                </div>
                <div style={{ fontSize: 11, color: 'var(--text-dim)', display: 'flex', gap: 6 }}>
                  <span style={{ fontFamily: 'var(--font-mono)' }}>{entry.shortSha}</span>
                  <span>·</span>
                  <span>{entry.author}</span>
                  <span>·</span>
                  <span>{entry.relativeTime}</span>
                </div>
              </button>
            ))}
          </div>

          {/* Selected Revision Patch / Comparison */}
          <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column' }}>
            {activeEntry && (
              <div
                style={{
                  padding: '8px 12px',
                  borderBottom: '1px solid var(--border-subtle)',
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                }}
              >
                <span style={{ fontSize: 11.5, color: 'var(--text-dim)' }}>
                  +{activeEntry.additions} / -{activeEntry.deletions}
                </span>
                <div style={{ display: 'flex', gap: 6 }}>
                  <button
                    type="button"
                    className="haru-scm-btn haru-scm-btn-xs"
                    onClick={() => void handleCompareRevision(activeEntry.sha)}
                  >
                    <PhosphorIcon icon={GitCompareIcon} size={11} strokeWidth={1.6} color="currentColor" />
                    View Parent Snapshot
                  </button>
                  <button
                    type="button"
                    className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                    onClick={() => handleOpenCommitInScm(activeEntry.sha)}
                  >
                    Inspect Commit in SCM
                  </button>
                </div>
              </div>
            )}
            <pre
              style={{
                flex: 1,
                margin: 0,
                padding: 12,
                overflow: 'auto',
                fontFamily: 'var(--font-mono)',
                fontSize: 11.5,
                lineHeight: 1.5,
                whiteSpace: 'pre-wrap',
              }}
            >
              {compareContent
                ? `── Parent snapshot (${compareContent.rev}) ──\n${compareContent.text}`
                : activeEntry?.patch || 'Select a commit to inspect its changes.'}
            </pre>
          </div>
        </div>
      </div>
    </div>
  );
}
