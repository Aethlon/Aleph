import { useCallback, useEffect, useState } from 'react';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  TrashIcon as Delete02Icon,
  GitBranchIcon,
  GitForkIcon,
  GlobeIcon as Globe02Icon,
  StackIcon as Layers01Icon,
  TagIcon as Tag01Icon,
  UploadSimpleIcon as Upload01Icon,
} from '@phosphor-icons/react';
import {
  scmAddRemote,
  scmAddWorktree,
  scmBranches,
  scmCheckout,
  scmCheckoutRemote,
  scmCompareBranches,
  scmCreateBranch,
  scmCreateTag,
  scmDeleteBranch,
  scmDeleteTag,
  scmMergeBranch,
  scmPruneWorktrees,
  scmPushTag,
  scmRebaseBranch,
  scmRemotes,
  scmRemoveRemote,
  scmRemoveWorktree,
  scmStashApply,
  scmStashDrop,
  scmStashPop,
  scmStashSave,
  scmStashes,
  scmTags,
  scmWorktrees,
  type ScmBranchComparison,
  type ScmBranchItem,
  type ScmRemoteItem,
  type ScmStashItem,
  type ScmTagItem,
  type ScmWorktreeItem,
} from '../../lib/api/scm';
import { useScmStore } from './scmStore';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';
import { branchDisplayName, branchMatchesSearch, remoteBranchParts } from './branchUtils';

interface RefTabProps {
  repoPath: string;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
}

export function BranchesTab({ repoPath, onStatusMessage }: RefTabProps) {
  const { refreshRepo, openCompareInWorkspace } = useScmStore();
  const [branches, setBranches] = useState<ScmBranchItem[]>([]);
  const [newName, setNewName] = useState('');
  const [search, setSearch] = useState('');
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const load = useCallback(async () => {
    if (!repoPath) return;
    setBranches(await scmBranches(repoPath));
  }, [repoPath]);

  useEffect(() => {
    void load();
  }, [load]);

  const currentBranch = branches.find((b) => b.isCurrent)?.name;
  const filtered = branches.filter((b) => branchMatchesSearch(b, search));
  const localBranches = filtered.filter((b) => !b.isRemote);
  const remoteBranches = filtered.filter((b) => b.isRemote);

  const checkoutBranch = async (b: ScmBranchItem) => {
    try {
      if (b.isRemote) {
        const { remote, short } = remoteBranchParts(b);
        await scmCheckoutRemote(repoPath, b.fullName || b.name, short);
        await Promise.all([load(), refreshRepo(repoPath)]);
        onStatusMessage(`Checked out ${short} tracking ${remote}/${short}`, 'success');
      } else {
        await scmCheckout(repoPath, b.name);
        await Promise.all([load(), refreshRepo(repoPath)]);
        onStatusMessage(`Checked out ${b.name}`, 'success');
      }
    } catch (err) {
      onStatusMessage(String(err), 'error');
    }
  };

  const renderBranchRow = (b: ScmBranchItem) => {
    const displayName = branchDisplayName(b);
    const remote = b.isRemote ? remoteBranchParts(b).remote : null;
    return (
      <div key={b.fullName} className="haru-scm-table-row">
        <div style={{ minWidth: 0 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <PhosphorIcon
              icon={GitBranchIcon}
              size={13}
              strokeWidth={1.6}
              color={b.isCurrent ? 'var(--accent)' : 'var(--text-dim)'}
            />
            <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5, fontWeight: b.isCurrent ? 600 : 400 }}>
              {displayName}
            </span>
            {b.isCurrent && <span className="haru-scm-ref-pill head">HEAD</span>}
            {b.isRemote && remote && <span className="haru-scm-kind-tag">{remote}</span>}
            {(b.ahead > 0 || b.behind > 0) && (
              <span className="haru-scm-branch-ab">
                {b.ahead > 0 ? `↑${b.ahead}` : ''}
                {b.behind > 0 ? `↓${b.behind}` : ''}
              </span>
            )}
            {b.upstream && (
              <span style={{ fontSize: 11, color: 'var(--text-dim)' }}>→ {b.upstream}</span>
            )}
          </div>
          <div style={{ fontSize: 11, color: 'var(--text-dim)', marginTop: 2 }} className="haru-scm-truncate">
            {b.lastCommitSummary}
          </div>
        </div>

        <div className="haru-scm-row-actions">
          {!b.isCurrent && (
            <>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() => void checkoutBranch(b)}
                title={b.isRemote ? `Create local tracking branch for ${b.name}` : undefined}
              >
                Checkout
              </button>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() =>
                  setConfirmReq({
                    title: `Merge "${b.name}" into "${currentBranch ?? 'HEAD'}"?`,
                    description: `Merges changes from ${b.name} into the active branch.`,
                    confirmLabel: 'Merge branch',
                    onConfirm: async () => {
                      const msg = await scmMergeBranch(repoPath, b.name);
                      await Promise.all([load(), refreshRepo(repoPath)]);
                      onStatusMessage(msg, 'success');
                    },
                  })
                }
              >
                Merge
              </button>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() =>
                  setConfirmReq({
                    title: `Rebase "${currentBranch ?? 'HEAD'}" onto "${b.name}"?`,
                    description: `Replays local commits on ${currentBranch ?? 'HEAD'} onto ${b.name}.`,
                    confirmLabel: 'Rebase',
                    danger: true,
                    onConfirm: async () => {
                      const msg = await scmRebaseBranch(repoPath, b.name);
                      await Promise.all([load(), refreshRepo(repoPath)]);
                      onStatusMessage(msg, 'success');
                    },
                  })
                }
              >
                Rebase
              </button>
              {currentBranch && (
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  onClick={() => openCompareInWorkspace(repoPath, b.name, currentBranch)}
                >
                  Compare
                </button>
              )}
              {!b.isRemote && (
                <button
                  type="button"
                  className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                  title="Delete branch"
                  onClick={() =>
                    setConfirmReq({
                      title: `Delete branch "${b.name}"?`,
                      description: 'Permanently removes this local branch pointer.',
                      confirmLabel: 'Delete branch',
                      danger: true,
                      onConfirm: async () => {
                        await scmDeleteBranch(repoPath, b.name, false);
                        await Promise.all([load(), refreshRepo(repoPath)]);
                        onStatusMessage(`Deleted branch ${b.name}`, 'info');
                      },
                    })
                  }
                >
                  <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="var(--error)" />
                </button>
              )}
            </>
          )}
        </div>
      </div>
    );
  };

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
        <input
          type="search"
          className="haru-scm-mini-input"
          placeholder="Filter local and remote branches…"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          aria-label="Filter branches"
          style={{ flex: '0 0 220px' }}
        />
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="New branch name…"
          value={newName}
          onChange={(e) => setNewName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && newName.trim()) {
              void scmCreateBranch(repoPath, newName.trim(), undefined, true)
                .then(async () => {
                  setNewName('');
                  await Promise.all([load(), refreshRepo(repoPath)]);
                  onStatusMessage(`Created and checked out branch`, 'success');
                })
                .catch((err) => onStatusMessage(String(err), 'error'));
            }
          }}
        />
        <button
          type="button"
          className="haru-scm-btn haru-scm-btn-primary"
          disabled={!newName.trim()}
          onClick={() =>
            void scmCreateBranch(repoPath, newName.trim(), undefined, true)
              .then(async () => {
                setNewName('');
                await Promise.all([load(), refreshRepo(repoPath)]);
                onStatusMessage(`Created and checked out branch`, 'success');
              })
              .catch((err) => onStatusMessage(String(err), 'error'))
          }
        >
          <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.6} color="currentColor" />
          New branch
        </button>
      </div>

      <div className="haru-scm-table-list">
        {localBranches.length > 0 && (
          <div className="haru-scm-branch-group-label">Local branches · {localBranches.length}</div>
        )}
        {localBranches.map(renderBranchRow)}
        {remoteBranches.length > 0 && (
          <div className="haru-scm-branch-group-label">
            Remote branches · {remoteBranches.length}
          </div>
        )}
        {remoteBranches.map(renderBranchRow)}
        {filtered.length === 0 && (
          <div className="haru-scm-empty-note">No branches match this filter.</div>
        )}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

export function StashesTab({ repoPath, onStatusMessage }: RefTabProps) {
  const { refreshRepo } = useScmStore();
  const [stashes, setStashes] = useState<ScmStashItem[]>([]);
  const [message, setMessage] = useState('');
  const [includeUntracked, setIncludeUntracked] = useState(true);
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const load = useCallback(async () => {
    if (!repoPath) return;
    setStashes(await scmStashes(repoPath));
  }, [repoPath]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Stash message (optional)…"
          value={message}
          onChange={(e) => setMessage(e.target.value)}
        />
        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontSize: 11.5, color: 'var(--text-dim)' }}>
          <input
            type="checkbox"
            checked={includeUntracked}
            onChange={(e) => setIncludeUntracked(e.target.checked)}
          />
          Include untracked
        </label>
        <button
          type="button"
          className="haru-scm-btn haru-scm-btn-primary"
          onClick={() =>
            void scmStashSave(repoPath, message, includeUntracked)
              .then(async () => {
                setMessage('');
                await Promise.all([load(), refreshRepo(repoPath)]);
                onStatusMessage('Saved changes to stash.', 'success');
              })
              .catch((err) => onStatusMessage(String(err), 'error'))
          }
        >
          <PhosphorIcon icon={Layers01Icon} size={12} strokeWidth={1.6} color="currentColor" />
          Stash Changes
        </button>
      </div>

      <div className="haru-scm-table-list">
        {stashes.map((s) => (
          <div key={s.index} className="haru-scm-table-row">
            <div style={{ minWidth: 0 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <span className="haru-scm-sha">{`stash@{${s.index}}`}</span>
                {s.branch && <span className="haru-scm-kind-tag">{s.branch}</span>}
                <span style={{ fontSize: 12.5 }}>{s.message}</span>
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-dim)', marginTop: 2 }}>
                {s.relativeTime}
              </div>
            </div>
            <div className="haru-scm-row-actions">
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() =>
                  void scmStashApply(repoPath, s.index)
                    .then(() => refreshRepo(repoPath))
                    .then(() => onStatusMessage(`Applied stash@{${s.index}}`, 'success'))
                    .catch((err) => onStatusMessage(String(err), 'error'))
                }
              >
                Apply
              </button>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() =>
                  void scmStashPop(repoPath, s.index)
                    .then(async () => {
                      await Promise.all([load(), refreshRepo(repoPath)]);
                      onStatusMessage(`Popped stash@{${s.index}}`, 'success');
                    })
                    .catch((err) => onStatusMessage(String(err), 'error'))
                }
              >
                Pop
              </button>
              <button
                type="button"
                className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                title="Drop stash"
                onClick={() =>
                  setConfirmReq({
                    title: `Drop stash@{${s.index}}?`,
                    description: `Permanently discards stashed snapshot "${s.message}".`,
                    confirmLabel: 'Drop stash',
                    danger: true,
                    onConfirm: async () => {
                      await scmStashDrop(repoPath, s.index);
                      await Promise.all([load(), refreshRepo(repoPath)]);
                      onStatusMessage(`Dropped stash@{${s.index}}`, 'info');
                    },
                  })
                }
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="var(--error)" />
              </button>
            </div>
          </div>
        ))}
        {stashes.length === 0 && <div className="haru-scm-empty-note">No stashes saved.</div>}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

export function TagsTab({ repoPath, onStatusMessage }: RefTabProps) {
  const { refreshRepo } = useScmStore();
  const [tags, setTags] = useState<ScmTagItem[]>([]);
  const [name, setName] = useState('');
  const [message, setMessage] = useState('');
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const load = useCallback(async () => {
    if (!repoPath) return;
    setTags(await scmTags(repoPath));
  }, [repoPath]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', gap: 8 }}>
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Tag name (e.g. v1.2.0)…"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Annotation message (optional)…"
          value={message}
          onChange={(e) => setMessage(e.target.value)}
        />
        <button
          type="button"
          className="haru-scm-btn haru-scm-btn-primary"
          disabled={!name.trim()}
          onClick={() =>
            void scmCreateTag(repoPath, name.trim(), undefined, message.trim() || undefined)
              .then(async () => {
                setName('');
                setMessage('');
                await Promise.all([load(), refreshRepo(repoPath)]);
                onStatusMessage('Created tag.', 'success');
              })
              .catch((err) => onStatusMessage(String(err), 'error'))
          }
        >
          <PhosphorIcon icon={Tag01Icon} size={12} strokeWidth={1.6} color="currentColor" />
          Create Tag
        </button>
      </div>

      <div className="haru-scm-table-list">
        {tags.map((t) => (
          <div key={t.name} className="haru-scm-table-row">
            <div style={{ minWidth: 0 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <PhosphorIcon icon={Tag01Icon} size={13} strokeWidth={1.6} color="var(--warning)" />
                <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5, fontWeight: 500 }}>
                  {t.name}
                </span>
                <span className="haru-scm-sha">{t.targetSha}</span>
                <span style={{ fontSize: 11, color: 'var(--text-dim)' }}>{t.relativeTime}</span>
              </div>
              {t.message && (
                <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>{t.message}</div>
              )}
            </div>
            <div className="haru-scm-row-actions">
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() =>
                  void scmPushTag(repoPath, t.name)
                    .then((msg) => onStatusMessage(msg, 'success'))
                    .catch((err) => onStatusMessage(String(err), 'error'))
                }
              >
                <PhosphorIcon icon={Upload01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                Push
              </button>
              <button
                type="button"
                className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                title="Delete tag"
                onClick={() =>
                  setConfirmReq({
                    title: `Delete local tag "${t.name}"?`,
                    description: 'Removes this tag reference locally.',
                    confirmLabel: 'Delete tag',
                    danger: true,
                    onConfirm: async () => {
                      await scmDeleteTag(repoPath, t.name);
                      await Promise.all([load(), refreshRepo(repoPath)]);
                      onStatusMessage(`Deleted tag ${t.name}`, 'info');
                    },
                  })
                }
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="var(--error)" />
              </button>
            </div>
          </div>
        ))}
        {tags.length === 0 && <div className="haru-scm-empty-note">No tags found.</div>}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

export function WorktreesTab({ repoPath, onStatusMessage }: RefTabProps) {
  const { setSelectedRepoPath, loadAll, refreshRepo } = useScmStore();
  const [worktrees, setWorktrees] = useState<ScmWorktreeItem[]>([]);
  const [branchName, setBranchName] = useState('');
  const [wtPath, setWtPath] = useState('');
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const load = useCallback(async () => {
    if (!repoPath) return;
    setWorktrees(await scmWorktrees(repoPath));
  }, [repoPath]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Worktree path…"
          value={wtPath}
          onChange={(e) => setWtPath(e.target.value)}
        />
        <button
          type="button"
          className="haru-scm-btn"
          onClick={() =>
            void openDialog({ directory: true, multiple: false, title: 'Choose Worktree Folder' }).then(
              (p) => {
                if (typeof p === 'string') setWtPath(p);
              },
            )
          }
        >
          Browse…
        </button>
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="New branch name…"
          value={branchName}
          onChange={(e) => setBranchName(e.target.value)}
        />
        <button
          type="button"
          className="haru-scm-btn haru-scm-btn-primary"
          disabled={!wtPath.trim() || !branchName.trim()}
          onClick={() =>
            void scmAddWorktree(repoPath, wtPath.trim(), branchName.trim(), true)
              .then(async () => {
                setWtPath('');
                setBranchName('');
                await Promise.all([load(), loadAll(true)]);
                onStatusMessage('Added worktree.', 'success');
              })
              .catch((err) => onStatusMessage(String(err), 'error'))
          }
        >
          Add Worktree
        </button>
        <button
          type="button"
          className="haru-scm-btn"
          onClick={() =>
            void scmPruneWorktrees(repoPath)
              .then(() => Promise.all([load(), refreshRepo(repoPath)]))
              .then(() => onStatusMessage('Pruned stale worktree metadata.', 'info'))
          }
        >
          Prune
        </button>
      </div>

      <div className="haru-scm-table-list">
        {worktrees.map((w) => (
          <div key={w.path} className="haru-scm-table-row">
            <div style={{ minWidth: 0 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <PhosphorIcon icon={GitForkIcon} size={13} strokeWidth={1.6} color="var(--accent)" />
                <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}>{w.branch ?? 'detached'}</span>
                {w.isMain && <span className="haru-scm-kind-tag">main</span>}
                <span className="haru-scm-sha">{w.headSha}</span>
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-dim)', marginTop: 2 }} className="haru-scm-truncate">
                {w.path}
              </div>
            </div>
            <div className="haru-scm-row-actions">
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() => setSelectedRepoPath(w.path)}
              >
                Focus
              </button>
              {!w.isMain && (
                <button
                  type="button"
                  className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                  title="Remove worktree"
                  onClick={() =>
                    setConfirmReq({
                      title: `Remove worktree at "${w.path}"?`,
                      description: 'Deletes this linked worktree checkout folder on disk.',
                      confirmLabel: 'Remove worktree',
                      danger: true,
                      onConfirm: async () => {
                        await scmRemoveWorktree(repoPath, w.path, true);
                        await Promise.all([load(), loadAll(true)]);
                        onStatusMessage('Worktree removed.', 'info');
                      },
                    })
                  }
                >
                  <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="var(--error)" />
                </button>
              )}
            </div>
          </div>
        ))}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

export function RemotesTab({ repoPath, onStatusMessage }: RefTabProps) {
  const { refreshRepo } = useScmStore();
  const [remotes, setRemotes] = useState<ScmRemoteItem[]>([]);
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const load = useCallback(async () => {
    if (!repoPath) return;
    setRemotes(await scmRemotes(repoPath));
  }, [repoPath]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', gap: 8 }}>
        <input
          type="text"
          className="haru-scm-mini-input"
          style={{ maxWidth: 140 }}
          placeholder="Remote name…"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Remote URL (HTTPS or SSH)…"
          value={url}
          onChange={(e) => setUrl(e.target.value)}
        />
        <button
          type="button"
          className="haru-scm-btn haru-scm-btn-primary"
          disabled={!name.trim() || !url.trim()}
          onClick={() =>
            void scmAddRemote(repoPath, name.trim(), url.trim())
              .then(async () => {
                setName('');
                setUrl('');
                await Promise.all([load(), refreshRepo(repoPath)]);
                onStatusMessage('Added remote.', 'success');
              })
              .catch((err) => onStatusMessage(String(err), 'error'))
          }
        >
          Add Remote
        </button>
      </div>

      <div className="haru-scm-table-list">
        {remotes.map((r) => (
          <div key={r.name} className="haru-scm-table-row">
            <div style={{ minWidth: 0 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <PhosphorIcon icon={Globe02Icon} size={13} strokeWidth={1.6} color="var(--accent)" />
                <strong>{r.name}</strong>
                {r.providerKind && <span className="haru-scm-kind-tag">{r.providerKind}</span>}
              </div>
              <div style={{ fontSize: 11, fontFamily: 'var(--font-mono)', color: 'var(--text-dim)', marginTop: 2 }}>
                {r.fetchUrl}
              </div>
            </div>
            <button
              type="button"
              className="haru-scm-icon-btn haru-scm-icon-btn-xs"
              title="Remove remote"
              onClick={() =>
                setConfirmReq({
                  title: `Remove remote "${r.name}"?`,
                  description: `Stops tracking remote ${r.name} (${r.fetchUrl}) locally.`,
                  confirmLabel: 'Remove remote',
                  danger: true,
                  onConfirm: async () => {
                    await scmRemoveRemote(repoPath, r.name);
                    await Promise.all([load(), refreshRepo(repoPath)]);
                  },
                })
              }
            >
              <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} color="var(--error)" />
            </button>
          </div>
        ))}
        {remotes.length === 0 && <div className="haru-scm-empty-note">No remotes configured.</div>}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}

export function BranchCompareTab({
  repoPath,
  initialBase,
  initialHead,
  onStatusMessage,
}: RefTabProps & { initialBase?: string; initialHead?: string }) {
  const [branches, setBranches] = useState<string[]>([]);
  const [baseRef, setBaseRef] = useState(initialBase ?? 'main');
  const [headRef, setHeadRef] = useState(initialHead ?? 'HEAD');
  const [comparison, setComparison] = useState<ScmBranchComparison | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!repoPath) return;
    void scmBranches(repoPath).then((list) => {
      const names = list.map((b) => b.name);
      setBranches(names);
      if (!initialBase) {
        const b = names.find((n) => n === 'main' || n === 'master') ?? names[0] ?? 'HEAD';
        setBaseRef(b);
      }
      if (!initialHead) {
        const h = list.find((b) => b.isCurrent)?.name ?? names[0] ?? 'HEAD';
        setHeadRef(h);
      }
    });
  }, [repoPath, initialBase, initialHead]);

  const runCompare = useCallback(async () => {
    if (!repoPath || !baseRef || !headRef) return;
    setLoading(true);
    try {
      setComparison(await scmCompareBranches(repoPath, baseRef, headRef));
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setLoading(false);
    }
  }, [repoPath, baseRef, headRef, onStatusMessage]);

  useEffect(() => {
    void runCompare();
  }, [runCompare]);

  return (
    <div className="haru-scm-panel-scroll">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <select className="haru-scm-select" value={baseRef} onChange={(e) => setBaseRef(e.target.value)}>
          {branches.map((b) => (
            <option key={b} value={b}>Base: {b}</option>
          ))}
        </select>
        <span style={{ color: 'var(--text-dim)' }}>…</span>
        <select className="haru-scm-select" value={headRef} onChange={(e) => setHeadRef(e.target.value)}>
          {branches.map((b) => (
            <option key={b} value={b}>Compare: {b}</option>
          ))}
        </select>
        {comparison && (
          <span className="haru-scm-ab-badge">
            ↑{comparison.ahead} ahead · ↓{comparison.behind} behind
          </span>
        )}
      </div>

      {loading && <div className="haru-scm-empty-note">Comparing branches…</div>}

      {comparison && !loading && (
        <>
          <div className="haru-scm-table-list">
            <div className="haru-scm-table-row">
              <strong>Commits ({comparison.commits.length})</strong>
            </div>
            {comparison.commits.map((c) => (
              <div key={c.sha} className="haru-scm-table-row">
                <div style={{ minWidth: 0 }}>
                  <span style={{ fontSize: 12.5, fontWeight: 500 }}>{c.summary}</span>
                  <div style={{ fontSize: 11, color: 'var(--text-dim)' }}>
                    <span className="haru-scm-sha">{c.shortSha}</span> · {c.author} · {c.relativeTime}
                  </div>
                </div>
              </div>
            ))}
          </div>

          <div className="haru-scm-table-list">
            <div className="haru-scm-table-row">
              <strong>Changed Files ({comparison.files.length})</strong>
            </div>
            {comparison.files.map((f) => (
              <div key={f.path} className="haru-scm-table-row">
                <span style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}>{f.path}</span>
                <span style={{ fontSize: 11 }}>
                  <span style={{ color: 'var(--success)' }}>+{f.additions}</span>{' '}
                  <span style={{ color: 'var(--error)' }}>-{f.deletions}</span>
                </span>
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
