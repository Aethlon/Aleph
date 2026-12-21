import { useEffect, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  WarningCircleIcon as Alert02Icon,
  GitBranchIcon, MagnifyingGlassIcon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  TrashIcon as Delete02Icon,
  GitCommitIcon,
  ArrowUUpLeftIcon as UndoIcon,
} from '@phosphor-icons/react';
import { MaterialFileIcon } from '../../components/panels/MaterialIcons';
import {
  scmAbortOperation,
  scmApplyHunk,
  scmCommit,
  scmDiscardFile,
  scmFileDiff,
  scmPush,
  scmStageAll,
  scmStageFile,
  scmUnstageAll,
  scmUnstageFile,
  type ScmDiffHunk,
  type ScmFileDiff,
} from '../../lib/api/scm';
import {
  gitConflicts,
  gitResolveConflictFile,
  gitResolveConflictRegion,
  type ConflictRegion,
  type ConflictFile,
} from '../../lib/api/git';
import { useScmStore } from './scmStore';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';

interface ChangesTabProps {
  repoPath: string;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
}

export default function ChangesTab({ repoPath, onStatusMessage }: ChangesTabProps) {
  const refreshRepo = useScmStore((s) => s.refreshRepo);
  const snapshot = useScmStore((s) => s.repoChangedFiles[repoPath]);
  const branch = useScmStore((s) => s.repositories.find((r) => r.path === repoPath)?.branch);
  const files = snapshot ?? [];
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState<'All' | 'Unstaged' | 'Staged' | 'Conflicts'>('All');
  const [preferred, select] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [conflicts, setConflicts] = useState<ConflictFile[]>([]);
  const [diffMode, setDiffMode] = useState<'inline' | 'split'>('inline');
  const [commitMsg, setCommitMsg] = useState('');
  const [amend, setAmend] = useState(false);
  const [committing, setCommitting] = useState(false);
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  useEffect(() => {
    void refreshRepo(repoPath).then(() => setFailed(!useScmStore.getState().repoChangedFiles[repoPath]));
  }, [repoPath, refreshRepo]);

  useEffect(() => {
    let current = true;
    if (snapshot?.some((f) => f.conflicted)) {
      void gitConflicts(repoPath).then((res) => {
        if (current) setConflicts(res.files);
      }).catch((e) => { if (current) onStatusMessage(String(e), 'error'); });
    }
    return () => { current = false; };
  }, [repoPath, snapshot, onStatusMessage]);

  const staged = files.filter((f) => f.staged && !f.conflicted);
  const unstaged = files.filter((f) => (f.unstaged || f.untracked) && !f.conflicted);
  const conflictedFiles = files.filter((f) => f.conflicted);
  const groups = { All: files, Unstaged: unstaged, Staged: staged, Conflicts: conflictedFiles };
  const term = query.trim().toLowerCase().replace(/\\/g, '/');
  const visible = groups[filter].filter((f) => f.path.toLowerCase().includes(term));
  const selected = visible.find((f) => f.path === preferred) ?? visible[0];
  const selectedPath = selected?.path;
  const [preview, setPreview] = useState<{path: string; data: ScmFileDiff | null}>();
  const diff = preview?.path === selectedPath ? preview?.data : undefined;
  useEffect(() => {
    if (!selectedPath) return;
    let current = true;
    void scmFileDiff(repoPath, selectedPath).then((data) => {
      if (current) setPreview({ path: selectedPath, data });
    }).catch(() => {
      if (current) setPreview({ path: selectedPath, data: null });
    });
    return () => { current = false; };
  }, [repoPath, selectedPath, snapshot]);

  const mutate = async (action: () => Promise<unknown>) => {
    if (busy || committing) return;
    setBusy(true);
    try {
      await action();
      await refreshRepo(repoPath);
    } catch (e) {
      onStatusMessage(String(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const handleStage = (path: string) => mutate(() => scmStageFile(repoPath, path));
  const handleUnstage = (path: string) => mutate(() => scmUnstageFile(repoPath, path));

  const handleHunk = (hunk: ScmDiffHunk, mode: 'stage' | 'unstage' | 'discard') => {
    if (mode === 'discard') {
      setConfirmReq({
        title: 'Discard hunk changes?',
        description: 'Unstaged edits inside this hunk will be permanently reverted in the working tree.',
        confirmLabel: 'Discard hunk',
        danger: true,
        onConfirm: async () => {
          await scmApplyHunk(repoPath, hunk.rawPatch, 'discard');
          await refreshRepo(repoPath);
        },
      });
      return;
    }
    void mutate(() => scmApplyHunk(repoPath, hunk.rawPatch, mode));
  };

  const handleDiscardFile = (path: string) => {
    setConfirmReq({
      title: `Discard changes in "${path}"?`,
      description: 'All uncommitted changes (or untracked file contents) for this path will be lost.',
      confirmLabel: 'Discard file',
      danger: true,
      onConfirm: async () => {
        await scmDiscardFile(repoPath, path);
        await refreshRepo(repoPath);
        onStatusMessage(`Discarded changes in ${path}`, 'info');
      },
    });
  };

  const canCommit = !!snapshot && !busy && !committing && !!commitMsg.trim() && !conflictedFiles.length && (amend || staged.length > 0);
  const handleCommit = async (andPush = false) => {
    if (!canCommit) return;
    setCommitting(true);
    try {
      await scmCommit(repoPath, commitMsg, amend);
      setCommitMsg('');
      setAmend(false);
      await refreshRepo(repoPath);
      if (andPush) {
        const pushRes = await scmPush(repoPath).catch((e) => {
          throw new Error(`Commit created, but push failed: ${e}`);
        });
        await refreshRepo(repoPath);
        onStatusMessage(`Committed and pushed: ${pushRes}`, 'success');
      } else {
        onStatusMessage('Created commit.', 'success');
      }
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setCommitting(false);
    }
  };

  const handleResolveRegion = async (path: string, region: ConflictRegion, kind: 'ours' | 'theirs') => {
    try {
      await gitResolveConflictRegion(repoPath, path, region.index, { kind });
      await refreshRepo(repoPath);
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleResolveFile = async (path: string, side: 'ours' | 'theirs') => {
    setConfirmReq({
      title: `Resolve all conflicts in "${path}" using ${side.toUpperCase()}?`,
      description: `All conflict regions in ${path} will keep the ${side} version and be staged.`,
      confirmLabel: `Accept all ${side}`,
      danger: true,
      onConfirm: async () => {
        await gitResolveConflictFile(repoPath, path, side);
        await refreshRepo(repoPath);
        onStatusMessage(`Resolved ${path}`, 'success');
      },
    });
  };

  const activeConflict = selected?.conflicted && conflicts.find((c) => c.path === selectedPath);
  const totals = visible.reduce((sum, f) => ({
    additions: sum.additions + f.additions, deletions: sum.deletions + f.deletions,
  }), { additions: 0, deletions: 0 });

  return (
    <div className="haru-scm-changes-split">
      {/* Left Changes & Commit Sidebar */}
      <div className="haru-scm-changes-left">
        <div className="haru-scm-inbox-tools">
          <div className="haru-scm-search-box">
            <PhosphorIcon icon={MagnifyingGlassIcon} size={14} />
            <input type="search" aria-label="Search changes" placeholder="Search files and folders…"
              value={query} onChange={(e) => setQuery(e.target.value)} />
          </div>
          <div className="haru-scm-filters" role="group" aria-label="Filter changes">
            {(Object.keys(groups) as Array<keyof typeof groups>).map((name) =>
              (name !== 'Conflicts' || groups[name].length > 0 || filter === name) && (
                <button key={name} aria-pressed={filter === name} className={`haru-scm-pr-filter-pill ${filter === name ? 'active' : ''}`}
                  onClick={() => setFilter(name)}>{name} {groups[name].length}</button>
              ))}
          </div>
          <div className="haru-scm-changes-summary">
            <span className="haru-scm-changes-count">{visible.length} file{visible.length === 1 ? '' : 's'}</span>
            <span className="haru-scm-add">+{totals.additions}</span>
            <span className="haru-scm-del">−{totals.deletions}</span>
            {!term && staged.length > 0 && filter !== 'Unstaged' && filter !== 'Conflicts' && (
              <button className="haru-scm-show-all" disabled={busy || committing} onClick={() => void mutate(() => scmUnstageAll(repoPath))}>Unstage all</button>
            )}
            {!term && unstaged.length > 0 && !conflictedFiles.length && filter !== 'Staged' && filter !== 'Conflicts' && (
              <button className="haru-scm-show-all" disabled={busy || committing} onClick={() => void mutate(() => scmStageAll(repoPath))}>Stage all</button>
            )}
          </div>
        </div>
        <div className="haru-scm-files-scroll">
          {/* Conflicted Section */}
          {conflictedFiles.length > 0 && (
            <div>
              <div className="haru-scm-group-header">
                <span className="haru-scm-text-error">
                  Merge Conflicts ({conflictedFiles.length})
                </span>
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-danger haru-scm-btn-xs"
                  onClick={() =>
                    setConfirmReq({
                      title: 'Abort active merge/rebase/cherry-pick?',
                      description:
                        'This cancels the in-progress merge or rebase and restores HEAD.',
                      confirmLabel: 'Abort operation',
                      danger: true,
                      onConfirm: async () => {
                        const msg = await scmAbortOperation(repoPath);
                        await refreshRepo(repoPath);
                        onStatusMessage(msg, 'info');
                      },
                    })
                  }
                >
                  Abort
                </button>
              </div>
            </div>
          )}
          {visible.map((file) => {
            const slash = file.path.lastIndexOf('/');
            const name = file.path.slice(slash + 1);
            const status = file.conflicted ? 'Conflict' : file.untracked ? 'New' : file.staged
              ? file.unstaged ? 'Partially staged' : 'Staged' : 'Unstaged';
            return (
              <div key={file.path} className={`haru-scm-change-row ${selectedPath === file.path ? 'selected' : ''}`}>
                <button className="haru-scm-pick" title={file.path} aria-current={selectedPath === file.path}
                  aria-label={`${file.path}, ${status}`} onClick={() => select(file.path)}>
                  <MaterialFileIcon name={name} />
                  <span className="haru-scm-change-path">
                    <span className="haru-scm-change-name">{name}</span>
                    <span className="haru-scm-change-dir">{status}{slash >= 0 && ` · ${file.path.slice(0, slash)}`}</span>
                  </span>
                  {file.additions > 0 && <span className="haru-scm-add">+{file.additions}</span>}
                  {file.deletions > 0 && <span className="haru-scm-del">−{file.deletions}</span>}
                </button>
                {!file.conflicted && <div className="haru-scm-change-actions">
                  {file.staged && <button className="haru-scm-icon-btn" aria-label={`Unstage ${file.path}`} title="Unstage file" onClick={() => void handleUnstage(file.path)}><PhosphorIcon icon={UndoIcon} size={13} /></button>}
                  {(file.unstaged || file.untracked) && <>
                    <button className="haru-scm-icon-btn" aria-label={`Stage ${file.path}`} title="Stage file" onClick={() => void handleStage(file.path)}><PhosphorIcon icon={Add01Icon} size={13} /></button>
                    <button className="haru-scm-icon-btn" aria-label={`Discard ${file.path}`} title="Discard changes" onClick={() => handleDiscardFile(file.path)}><PhosphorIcon icon={Delete02Icon} size={13} /></button>
                  </>}
                </div>}
              </div>
            );
          })}
          {!visible.length && <div className="haru-scm-empty-note">
            {!snapshot ? failed ? 'Unable to load changes.' : 'Loading changes…' : !files.length ? 'Working tree is clean.' : 'No matching changes.'}
            {!!files.length && <button className="haru-scm-show-all" onClick={() => { setFilter('All'); setQuery(''); }}>Clear filters</button>}
          </div>}
        </div>
        <div className="haru-scm-commit-box">
          <div className="haru-scm-target">
            <PhosphorIcon icon={GitBranchIcon} size={14} />
            <span className="haru-scm-truncate" title={branch ?? 'HEAD'}>{branch ?? 'HEAD'}</span>
            <span>{conflictedFiles.length ? 'Resolve conflicts first' : `${staged.length} staged`}</span>
          </div>
          <textarea
            className="haru-scm-textarea" aria-label="Commit message" disabled={committing}
            placeholder="Commit summary & description…"
            value={commitMsg}
            onChange={(e) => setCommitMsg(e.target.value)}
            onKeyDown={(e) => {
              if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
                void handleCommit(false);
              }
            }}
          />
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
            <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 11, color: 'var(--text-dim)', cursor: 'pointer' }}>
              <input
                type="checkbox"
                checked={amend} disabled={committing}
                onChange={(e) => setAmend(e.target.checked)}
              />
              Amend
            </label>
            <div style={{ display: 'flex', gap: 5 }}>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                disabled={!canCommit}
                onClick={() => void handleCommit(false)}
              >
                <PhosphorIcon icon={GitCommitIcon} size={11} strokeWidth={1.6} color="currentColor" />
                Commit
              </button>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                disabled={!canCommit}
                onClick={() => void handleCommit(true)}
              >
                Commit & Push
              </button>
            </div>
          </div>
        </div>
      </div>

      {/* Right Hunk Diff & Conflict Resolver */}
      <div className="haru-scm-diff-pane">
        <div className="haru-scm-diff-header">
          <div className="haru-scm-target">
            <PhosphorIcon icon={GitBranchIcon} size={14} />
            <span className="haru-scm-truncate" title={branch ?? 'HEAD'}>{branch ?? 'HEAD'}</span>
            {selected && !selected.conflicted && <>
              {selected.staged && <button disabled={busy || committing} className="haru-scm-btn haru-scm-btn-xs" onClick={() => void handleUnstage(selected.path)}>Unstage file</button>}
              {(selected.unstaged || selected.untracked) && <button disabled={busy || committing} className="haru-scm-btn haru-scm-btn-xs" onClick={() => void handleStage(selected.path)}>Stage file</button>}
            </>}
          </div>
          <div className="haru-scm-target">
          <span className="haru-scm-truncate" title={selectedPath} style={{ fontFamily: 'var(--font-mono)' }}>
            {selectedPath ?? 'No file selected'}
          </span>
          <div className="haru-scm-segmented" role="group" aria-label="Diff view mode">
            <button
              type="button"
              aria-pressed={diffMode === 'inline'} className={diffMode === 'inline' ? 'active' : ''}
              onClick={() => setDiffMode('inline')}
            >
              Inline
            </button>
            <button
              type="button"
              aria-pressed={diffMode === 'split'} className={diffMode === 'split' ? 'active' : ''}
              onClick={() => setDiffMode('split')}
            >
              Side-by-side
            </button>
          </div>
          </div>
        </div>

        <div key={selectedPath} className="haru-scm-diff-scroll">
          {selectedPath && !activeConflict && !diff && <div className="haru-scm-empty-note">{diff === null ? 'Could not load this diff.' : 'Loading diff…'}</div>}
          {diff && !activeConflict && !diff.binary && !diff.stagedHunks.length && !diff.unstagedHunks.length && <div className="haru-scm-empty-note">No text changes to display.</div>}
          {!selectedPath && (
            <div className="haru-scm-empty-state">
              <PhosphorIcon
                icon={CheckmarkCircle01Icon}
                size={22}
                strokeWidth={1.4}
                color="var(--text-dim)"
              />
              <span>Select a changed file to inspect inline or side-by-side diffs and stage individual hunks.</span>
            </div>
          )}

          {/* Conflict Region Resolver */}
          {activeConflict && (
            <div className="haru-scm-hunk-card">
              <div className="haru-scm-hunk-header">
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, color: 'var(--error)' }}>
                  <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.6} color="var(--error)" />
                  Merge Conflicts ({activeConflict.regions.length} region(s))
                </span>
                <div style={{ display: 'flex', gap: 6 }}>
                  <button
                    type="button"
                    className="haru-scm-btn haru-scm-btn-xs"
                    onClick={() => void handleResolveFile(activeConflict.path, 'ours')}
                  >
                    Accept All Ours
                  </button>
                  <button
                    type="button"
                    className="haru-scm-btn haru-scm-btn-xs"
                    onClick={() => void handleResolveFile(activeConflict.path, 'theirs')}
                  >
                    Accept All Theirs
                  </button>
                </div>
              </div>
              {activeConflict.regions.map((region) => (
                <div key={region.index} style={{ padding: 10, borderBottom: '1px solid var(--border-subtle)' }}>
                  <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 6, fontSize: 11 }}>
                    <span>
                      Region #{region.index + 1} (lines {region.start_line}–{region.end_line})
                    </span>
                    <div style={{ display: 'flex', gap: 6 }}>
                      <button
                        type="button"
                        className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                        onClick={() => void handleResolveRegion(activeConflict.path, region, 'ours')}
                      >
                        Keep {region.ours_label || 'Ours'}
                      </button>
                      <button
                        type="button"
                        className="haru-scm-btn haru-scm-btn-xs"
                        onClick={() => void handleResolveRegion(activeConflict.path, region, 'theirs')}
                      >
                        Keep {region.theirs_label || 'Theirs'}
                      </button>
                    </div>
                  </div>
                  <div className="haru-scm-diff-split-grid">
                    <pre style={{ margin: 0, padding: 8, background: 'var(--diff-added)', overflowX: 'auto' }}>
                      {region.ours_text || '(empty)'}
                    </pre>
                    <pre style={{ margin: 0, padding: 8, background: 'var(--diff-removed)', overflowX: 'auto' }}>
                      {region.theirs_text || '(empty)'}
                    </pre>
                  </div>
                </div>
              ))}
            </div>
          )}

          {/* Staged & Unstaged Hunk Lists */}
          {diff?.binary && (
            <div className="haru-scm-empty-note">Binary file modified (diff preview unavailable).</div>
          )}

          {diff?.stagedHunks.map((hunk) => (
            <HunkView
              key={`staged-${hunk.index}`}
              label="Staged"
              hunk={hunk}
              mode={diffMode}
              onPrimary={() => handleHunk(hunk, 'unstage')}
              primaryLabel="Unstage Hunk"
            />
          ))}

          {diff?.unstagedHunks.map((hunk) => (
            <HunkView
              key={`unstaged-${hunk.index}`}
              label={diff.isNew ? 'Untracked' : 'Unstaged'}
              hunk={hunk}
              mode={diffMode}
              onPrimary={() =>
                diff.isNew
                  ? void handleStage(diff.path)
                  : handleHunk(hunk, 'stage')
              }
              primaryLabel={diff.isNew ? 'Stage File' : 'Stage Hunk'}
              onDiscard={diff.isNew ? undefined : () => handleHunk(hunk, 'discard')}
            />
          ))}
        </div>
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

function HunkView({
  label,
  hunk,
  mode,
  primaryLabel,
  onPrimary,
  onDiscard,
}: {
  label: string;
  hunk: ScmDiffHunk;
  mode: 'inline' | 'split';
  primaryLabel: string;
  onPrimary: () => void;
  onDiscard?: () => void;
}) {
  return (
    <div className="haru-scm-hunk-card">
      <div className="haru-scm-hunk-header">
        <span>
          <strong>{label}</strong> · {hunk.header}
        </span>
        <div style={{ display: 'flex', gap: 5 }}>
          {onDiscard && (
            <button
              type="button"
              className="haru-scm-btn haru-scm-btn-danger haru-scm-btn-xs"
              onClick={onDiscard}
            >
              Discard Hunk
            </button>
          )}
          <button
            type="button"
            className="haru-scm-btn haru-scm-btn-xs"
            onClick={onPrimary}
          >
            {primaryLabel}
          </button>
        </div>
      </div>

      {mode === 'inline' ? (
        <div>
          {hunk.lines.map((line, idx) => (
            <div
              key={idx}
              className={`haru-scm-diff-line ${line.origin === '+' ? 'add' : line.origin === '-' ? 'del' : ''}`}
            >
              <span className="haru-scm-diff-ln">{line.oldLineno ?? ''}</span>
              <span className="haru-scm-diff-ln">{line.newLineno ?? ''}</span>
              <span className="haru-scm-diff-origin">{line.origin}</span>
              <span>{line.content}</span>
            </div>
          ))}
        </div>
      ) : (
        <div>
          {hunk.lines.map((line, idx) => {
            const isAdd = line.origin === '+';
            const isDel = line.origin === '-';
            return (
              <div key={idx} className="haru-scm-diff-split-grid">
                <div className={`haru-scm-diff-split-cell ${isDel ? 'del' : ''}`}>
                  <span className="haru-scm-diff-ln">{!isAdd ? (line.oldLineno ?? '') : ''}</span>
                  <span>{!isAdd ? line.content : ''}</span>
                </div>
                <div className={`haru-scm-diff-split-cell ${isAdd ? 'add' : ''}`}>
                  <span className="haru-scm-diff-ln">{!isDel ? (line.newLineno ?? '') : ''}</span>
                  <span>{!isDel ? line.content : ''}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
