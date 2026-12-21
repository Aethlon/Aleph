import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  DownloadSimpleIcon as Download01Icon,
  FunnelIcon as FilterIcon,
  GitBranchIcon,
  GitCommitIcon,
  GitDiffIcon as GitCompareIcon,
  GitPullRequestIcon,
  GithubLogoIcon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
  UploadSimpleIcon as Upload01Icon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import {
  scmAuthStatus,
  scmBranches,
  scmFetch,
  scmPull,
  scmPush,
  type ScmBranchItem,
  type ScmProviderConnection,
} from '../../lib/api/scm';
import { useScmStore, visibleScmRepositories } from './scmStore';
import { useHaruStore } from '../../store/haruStore';
import ScmSidebar from './ScmSidebar';
import CommitGraphTab from './CommitGraphTab';
import ChangesTab from './ChangesTab';
import { NewPullRequestModal, PullRequestDetailTab } from './PullRequestsTab';
import {
  BranchCompareTab,
  BranchesTab,
  RemotesTab,
  StashesTab,
  TagsTab,
  WorktreesTab,
} from './RefsTab';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';
import ScmStateCard from './ScmStateCard';
import GitHubConnectModal from './GitHubConnectModal';
import './scm.css';
import './scm-minimal.css';

export default function ScmView() {
  const {
    repositories,
    openProjectPaths,
    invalidProjectPaths,
    selectedRepoPath,
    tabs,
    activeTabId,
    branchFilter,
    commitSearch,
    includeMerges,
    setSelectedRepoPath,
    setActiveTabId,
    closeTab,
    openTab,
    setBranchFilter,
    setCommitSearch,
    setIncludeMerges,
    loadAll,
    ensureProjectRepositories,
    refreshRepo,
    refreshPullRequests,
    refreshConnections,
    openCompareInWorkspace,
    connections,
    repoError,
    prError,
  } = useScmStore();

  const [branches, setBranches] = useState<ScmBranchItem[]>([]);
  const [filterOpen, setFilterOpen] = useState(false);
  const [newPrOpen, setNewPrOpen] = useState(false);
  const [toast, setToast] = useState<{ msg: string; tone: 'info' | 'error' | 'success' } | null>(null);
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);
  const [syncBusy, setSyncBusy] = useState(false);
  const [githubModalOpen, setGithubModalOpen] = useState(false);
  const [githubAuth, setGithubAuth] = useState<{ authenticated: boolean } | null>(null);

  const showStatus = useCallback((msg: string, tone: 'info' | 'error' | 'success' = 'info') => {
    setToast({ msg, tone });
  }, []);

  useEffect(() => {
    void loadAll(false);
  }, [loadAll]);

  // Keep the PR inbox fresh while Source Control is open.
  useEffect(() => {
    const timer = window.setInterval(() => {
      if (document.visibilityState === 'visible') void refreshPullRequests('all');
    }, 60000);
    return () => window.clearInterval(timer);
  }, [refreshPullRequests]);

  // Source Control should follow the projects that are actually open, not only
  // the folders that were explicitly registered or scanned.
  const projects = useHaruStore((s) => s.projects);
  const currentProject = useHaruStore((s) => s.currentProject);
  const lastProjectRef = useRef<string | null>(null);
  useEffect(() => {
    if (projects.length === 0) return;
    const preferred = currentProject?.path ?? null;
    if (preferred && lastProjectRef.current === preferred) return;
    lastProjectRef.current = preferred;
    void ensureProjectRepositories(
      projects.map((project) => project.path),
      preferred ?? projects[0]?.path,
    );
  }, [projects, currentProject, ensureProjectRepositories]);

  // Listen to backend multi-repo filesystem watcher & registry events
  useEffect(() => {
    let unlistenRepo: (() => void) | null = null;
    let unlistenReg: (() => void) | null = null;
    let disposed = false;

    void Promise.all([
      listen<{ repoPath?: string }>('scm:repo-updated', (ev) => {
        if (!disposed) void refreshRepo(ev.payload?.repoPath);
      }),
      listen('scm:registry-changed', () => {
        if (!disposed) void loadAll(false);
      }),
    ])
      .then(([u1, u2]) => {
        if (disposed) {
          u1();
          u2();
        } else {
          unlistenRepo = u1;
          unlistenReg = u2;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlistenRepo?.();
      unlistenReg?.();
    };
  }, [refreshRepo, loadAll]);

  useEffect(() => {
    if (!selectedRepoPath) {
      setBranches([]);
      return;
    }
    void scmBranches(selectedRepoPath)
      .then(setBranches)
      .catch(() => setBranches([]));
  }, [selectedRepoPath, repositories]);

  const activeTab = tabs.find((t) => t.id === activeTabId) ?? tabs[0];
  const visibleRepositories = visibleScmRepositories(
    repositories,
    openProjectPaths,
    invalidProjectPaths,
  );
  const activeRepo = repositories.find((r) => r.path === (activeTab?.repoPath || selectedRepoPath));
  const effectiveRepoPath = activeTab?.repoPath || selectedRepoPath || '';
  const githubHost = activeRepo?.providerHost || 'github.com';
  const githubConnection = connections.find((c) => c.provider === 'github' && c.connected);
  const githubConnected = Boolean(githubConnection || githubAuth?.authenticated);

  useEffect(() => {
    let alive = true;
    void Promise.resolve(scmAuthStatus('github', githubHost))
      .then((status) => {
        if (alive) setGithubAuth({ authenticated: Boolean(status?.authenticated) });
      })
      .catch(() => {
        if (alive) setGithubAuth(null);
      });
    return () => {
      alive = false;
    };
  }, [githubHost, connections]);

  const handleGithubConnected = (conn: ScmProviderConnection) => {
    setGithubAuth({ authenticated: true });
    showStatus(`Connected GitHub as ${conn.account ? `@${conn.account}` : conn.host}`, 'success');
    void refreshConnections();
    setGithubModalOpen(false);
  };
  const repoUnavailable =
    !!effectiveRepoPath &&
    invalidProjectPaths.some(
      (path) => path.replace(/\\/g, '/').toLowerCase() === effectiveRepoPath.replace(/\\/g, '/').toLowerCase(),
    );

  // A path-scoped error belongs to the repo it was raised for. Leaving it up
  // after the user switches repositories made a healthy repo look broken.
  useEffect(() => {
    setToast(null);
  }, [effectiveRepoPath, repoUnavailable]);

  const handleSync = async (kind: 'fetch' | 'pull' | 'push', forcePush = false) => {
    if (!effectiveRepoPath) return;
    setSyncBusy(true);
    try {
      const msg =
        kind === 'fetch'
          ? await scmFetch(effectiveRepoPath)
          : kind === 'pull'
            ? await scmPull(effectiveRepoPath)
            : await scmPush(effectiveRepoPath, undefined, undefined, forcePush, false);
      await refreshRepo(effectiveRepoPath);
      void scmBranches(effectiveRepoPath)
        .then(setBranches)
        .catch(() => {});
      showStatus(msg, 'success');
    } catch (e) {
      showStatus(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setSyncBusy(false);
    }
  };

  return (
    <div className="haru-scm-root">
      <ScmSidebar
        onStatusMessage={showStatus}
        onOpenNewPrModal={() => setNewPrOpen(true)}
      />

      <div className="haru-scm-main">
        {/* Top Tab Strip */}
        <div className="haru-scm-tabs-bar" role="tablist" aria-label="SCM workspace tabs">
          {tabs.map((tab) => {
            const isActive = tab.id === activeTab?.id;
            const icon =
              tab.kind === 'changes'
                ? GitCompareIcon
                : tab.kind === 'pr'
                  ? GitPullRequestIcon
                  : tab.kind === 'branches'
                    ? GitBranchIcon
                    : GitCommitIcon;

            return (
              <div
                key={tab.id}
                role="tab"
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) {
                    e.preventDefault();
                    setActiveTabId(tab.id);
                  }
                }}
                aria-selected={isActive}
                className={`haru-scm-tab ${isActive ? 'active' : ''}`}
                onClick={() => setActiveTabId(tab.id)}
              >
                <PhosphorIcon
                  icon={icon}
                  size={13}
                  strokeWidth={1.6}
                  color={isActive ? 'var(--accent)' : 'var(--text-dim)'}
                />
                <span>{tab.title}</span>
                {typeof tab.badgeCount === 'number' && tab.badgeCount > 0 && (
                  <span className="haru-scm-count-pill">{tab.badgeCount}</span>
                )}
                {tab.closable !== false && (
                  <button
                    type="button"
                    className="haru-scm-tab-close"
                    aria-label={`Close ${tab.title}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(tab.id);
                    }}
                  >
                    <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.7} color="currentColor" />
                  </button>
                )}
              </div>
            );
          })}
        </div>

        {/* Workspace Controls Bar */}
        <div className="haru-scm-toolbar">
          <div className="haru-scm-toolbar-left">
            <select
              className="haru-scm-select"
              aria-label="Active repository"
              value={selectedRepoPath ?? ''}
              onChange={(e) => setSelectedRepoPath(e.target.value || null)}
            >
              {visibleRepositories.length === 0 && <option value="">No repositories</option>}
              {visibleRepositories.map((r) => (
                <option key={r.id} value={r.path}>
                  {r.name}
                </option>
              ))}
            </select>

            {activeTab?.kind === 'graph' && (
              <select
                className="haru-scm-select"
                aria-label="Branch scope"
                value={branchFilter}
                onChange={(e) => setBranchFilter(e.target.value)}
              >
                <option value="__all__">All Branches</option>
                {branches.some((b) => !b.isRemote) && (
                  <optgroup label="Local">
                    {branches
                      .filter((b) => !b.isRemote)
                      .map((b) => (
                        <option key={b.fullName} value={b.name}>
                          {b.name}
                        </option>
                      ))}
                  </optgroup>
                )}
                {branches.some((b) => b.isRemote) && (
                  <optgroup label="Remote">
                    {branches
                      .filter((b) => b.isRemote)
                      .map((b) => (
                        <option key={b.fullName} value={b.name}>
                          {b.name}
                        </option>
                      ))}
                  </optgroup>
                )}
              </select>
            )}

            {effectiveRepoPath && (
              <div style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  disabled={syncBusy}
                  onClick={() => void handleSync('fetch')}
                  title="Fetch from remote"
                >
                  <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.6} color="currentColor" />
                  Fetch
                </button>
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  disabled={syncBusy}
                  onClick={() => void handleSync('pull')}
                  title="Pull upstream changes"
                >
                  <PhosphorIcon icon={Download01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                  Pull
                </button>
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  disabled={syncBusy}
                  onClick={() => void handleSync('push')}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setConfirmReq({
                      title: 'Force push with lease?',
                      description: `Overwrites remote branch tip on "${activeRepo?.branch ?? 'current branch'}" only if upstream matches local tracking state.`,
                      confirmLabel: 'Force push (--force-with-lease)',
                      danger: true,
                      onConfirm: () => handleSync('push', true),
                    });
                  }}
                  title="Push commits (right-click for force-with-lease)"
                >
                  <PhosphorIcon icon={Upload01Icon} size={11} strokeWidth={1.6} color="currentColor" />
                  Push
                </button>
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  onClick={() => openCompareInWorkspace(effectiveRepoPath)}
                  title="Compare branches"
                >
                  <PhosphorIcon icon={GitCompareIcon} size={11} strokeWidth={1.6} color="currentColor" />
                  Compare
                </button>
              </div>
            )}
          </div>

          <div className="haru-scm-toolbar-right">
            {activeTab?.kind === 'graph' && (
              <>
                <div className="haru-scm-search-box">
                  <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.6} color="var(--text-dim)" />
                  <input
                    type="search"
                    placeholder="Search commits…"
                    aria-label="Search commits"
                    value={commitSearch}
                    onChange={(e) => setCommitSearch(e.target.value)}
                  />
                </div>

                <div className="haru-scm-rel">
                  <button
                    type="button"
                    className="haru-scm-icon-btn"
                    title="Graph filters"
                    aria-label="Filter commit graph"
                    onClick={() => setFilterOpen((v) => !v)}
                  >
                    <PhosphorIcon icon={FilterIcon} size={14} strokeWidth={1.6} color="currentColor" />
                  </button>
                  {filterOpen && (
                    <div className="haru-scm-popover-menu" style={{ padding: 10, minWidth: 200 }}>
                      <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, cursor: 'pointer' }}>
                        <input
                          type="checkbox"
                          checked={includeMerges}
                          onChange={(e) => setIncludeMerges(e.target.checked)}
                        />
                        Include merge commits
                      </label>
                    </div>
                  )}
                </div>
              </>
            )}

          </div>
        </div>

        {toast && (
          <div className={`haru-scm-toast ${toast.tone}`} role="status">
            <span>{toast.msg}</span>
            <button
              type="button"
              className="haru-scm-icon-btn haru-scm-icon-btn-xs"
              aria-label="Dismiss notification"
              onClick={() => setToast(null)}
            >
              <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.7} color="currentColor" />
            </button>
          </div>
        )}

        {(repoError || prError || !githubConnected) && (
          <div className="haru-scm-state-stack">
            {!githubConnected && (
              <ScmStateCard
                tone="warning"
                icon={GithubLogoIcon}
                title="GitHub OAuth isn't linked"
                description="Connect GitHub to sync pull requests, reviews and CI checks for this repository."
              >
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs haru-scm-btn-primary"
                  onClick={() => setGithubModalOpen(true)}
                >
                  Connect GitHub
                </button>
              </ScmStateCard>
            )}
            {repoError && (
              <ScmStateCard
                tone="error"
                icon={WarningCircleIcon}
                title="Repository scan failed"
                description={repoError}
              >
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  onClick={() => void loadAll(true)}
                >
                  Retry
                </button>
              </ScmStateCard>
            )}
            {prError && (
              <ScmStateCard
                tone="error"
                icon={WarningCircleIcon}
                title="Couldn't load pull requests"
                description={prError}
              >
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  onClick={() => void refreshPullRequests('all')}
                >
                  Retry
                </button>
              </ScmStateCard>
            )}
          </div>
        )}

        {/* Active Workspace Pane */}
        <div className="haru-scm-body">
          {!effectiveRepoPath ? (
            <div className="haru-scm-state-wrap">
              <ScmStateCard
                tone="info"
                icon={GitBranchIcon}
                title="No Git repository selected"
                description="Add a repository or authorize a directory using the + button in the Source Control sidebar."
              >
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs haru-scm-btn-primary"
                  onClick={() =>
                    openTab({
                      id: 'tab:graph',
                      kind: 'graph',
                      title: 'Commit Graph',
                      repoPath: '',
                      closable: false,
                    })
                  }
                >
                  Discover repositories
                </button>
              </ScmStateCard>
            </div>
          ) : (
            <>
              {activeTab?.kind === 'graph' && !repoUnavailable && (
                <CommitGraphTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'graph' && repoUnavailable && (
                <div className="haru-scm-state-wrap">
                  <ScmStateCard
                    tone="error"
                    icon={WarningCircleIcon}
                    title="Repository path is unavailable"
                    description={`${effectiveRepoPath} no longer exists. Pick another repository or remove it from Source Control.`}
                  />
                </div>
              )}
              {activeTab?.kind === 'changes' && (
                <ChangesTab key={effectiveRepoPath} repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'pr' && activeTab.prNumber && (
                <PullRequestDetailTab
                  key={JSON.stringify([activeTab.repoPath, activeTab.prNumber])}
                  repoPath={activeTab.repoPath}
                  prNumber={activeTab.prNumber}
                  onStatusMessage={showStatus}
                />
              )}
              {activeTab?.kind === 'branches' && (
                <BranchesTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'stashes' && (
                <StashesTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'tags' && (
                <TagsTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'worktrees' && (
                <WorktreesTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'remotes' && (
                <RemotesTab repoPath={effectiveRepoPath} onStatusMessage={showStatus} />
              )}
              {activeTab?.kind === 'compare' && (
                <BranchCompareTab
                  repoPath={effectiveRepoPath}
                  initialBase={activeTab.compareBase}
                  initialHead={activeTab.compareHead}
                  onStatusMessage={showStatus}
                />
              )}
            </>
          )}
        </div>
      </div>

      <NewPullRequestModal
        open={newPrOpen}
        repoPath={effectiveRepoPath || null}
        onClose={() => setNewPrOpen(false)}
        onStatusMessage={showStatus}
      />

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
      <GitHubConnectModal
        open={githubModalOpen}
        onClose={() => setGithubModalOpen(false)}
        onConnected={handleGithubConnected}
      />
    </div>
  );
}
