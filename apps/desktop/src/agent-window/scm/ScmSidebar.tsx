import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  CaretDownIcon as ArrowDown01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  TrashIcon as Delete02Icon,
  DownloadSimpleIcon as Download01Icon,
  FolderPlusIcon as FolderAddIcon,
  GitBranchIcon,
  GitCommitIcon,
  GitDiffIcon as GitCompareIcon,
  GitForkIcon,
  GitPullRequestIcon,
  GithubLogoIcon,
  GlobeIcon as Globe02Icon,
  StackIcon as Layers01Icon,
  DotsThreeIcon as MoreHorizontalIcon,
  PushPinIcon as PinIcon,
  ArrowClockwiseIcon as RefreshIcon,
  TagIcon as Tag01Icon,
  UploadSimpleIcon as Upload01Icon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import {
  scmAddRepository,
  scmAuthStatus,
  scmAuthorizeDirectory,
  scmBranches,
  scmCheckout,
  scmCheckoutRemote,
  scmCreateBranch,
  scmFetch,
  scmPinRepository,
  scmPull,
  scmPush,
  scmRemoveRepository,
  type ScmAuthStatus,
  type ScmBranchItem,
  type ScmProviderConnection,
  type ScmPullRequestSummary,
  type ScmRepository,
} from '../../lib/api/scm';
import { useScmStore, visibleScmRepositories, type ScmPrFilter, type ScmTabKind } from './scmStore';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';
import GitHubConnectModal from './GitHubConnectModal';
import ScmStateCard from './ScmStateCard';
import { branchMatchesSearch, remoteBranchParts } from './branchUtils';
import './scm-sidebar.css';

interface ScmSidebarProps {
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
  onOpenNewPrModal: () => void;
}

interface FloatingMenuProps {
  open: boolean;
  anchor: HTMLElement | null;
  onClose: () => void;
  align?: 'start' | 'end';
  offset?: number;
  className?: string;
  role?: string;
  ariaLabel?: string;
  children: ReactNode;
}

interface FloatingMenuPosition {
  top: number;
  left: number;
  maxHeight: number;
}

/**
 * Viewport-aware popover used by the SCM sidebar. It renders in a portal so
 * menus are never clipped by the sidebar scroll area or the rounded canvas,
 * follows its trigger while the window scrolls/resizes, and closes on outside
 * pointer input or Escape.
 */
function FloatingMenu({
  open,
  anchor,
  onClose,
  align = 'end',
  offset = 6,
  className = '',
  role,
  ariaLabel,
  children,
}: FloatingMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const [position, setPosition] = useState<FloatingMenuPosition | null>(null);

  const reposition = useCallback(() => {
    const menu = menuRef.current;
    if (!anchor || !menu) return;
    if (!anchor.isConnected) {
      onCloseRef.current();
      return;
    }
    const anchorRect = anchor.getBoundingClientRect();
    const viewportW = window.innerWidth || document.documentElement.clientWidth || 1024;
    const viewportH = window.innerHeight || document.documentElement.clientHeight || 768;
    if (
      anchorRect.bottom < 0 ||
      anchorRect.top > viewportH ||
      anchorRect.right < 0 ||
      anchorRect.left > viewportW
    ) {
      onCloseRef.current();
      return;
    }

    const margin = 8;
    const menuRect = menu.getBoundingClientRect();
    const menuWidth = Math.ceil(menuRect.width || menu.offsetWidth || 220);
    const menuHeight = Math.ceil(menuRect.height || menu.offsetHeight || 0);
    const maxLeft = Math.max(margin, viewportW - menuWidth - margin);
    const desiredLeft = align === 'start' ? anchorRect.left : anchorRect.right - menuWidth;
    const left = Math.round(Math.min(Math.max(margin, desiredLeft), maxLeft));

    const spaceBelow = viewportH - anchorRect.bottom - offset - margin;
    const spaceAbove = anchorRect.top - offset - margin;
    const placeAbove = menuHeight > spaceBelow && spaceAbove > spaceBelow;
    const available = Math.max(120, placeAbove ? spaceAbove : spaceBelow);
    const maxHeight = Math.round(Math.min(available, Math.max(120, viewportH - margin * 2)));
    const renderedHeight = Math.min(menuHeight || maxHeight, maxHeight);
    const rawTop = placeAbove
      ? anchorRect.top - offset - renderedHeight
      : anchorRect.bottom + offset;
    const top = Math.round(
      Math.min(Math.max(margin, rawTop), Math.max(margin, viewportH - renderedHeight - margin)),
    );

    setPosition((prev) => {
      if (prev && prev.top === top && prev.left === left && prev.maxHeight === maxHeight) {
        return prev;
      }
      return { top, left, maxHeight };
    });
  }, [align, anchor, offset]);

  useLayoutEffect(() => {
    if (!open) {
      setPosition(null);
      return;
    }
    reposition();
  }, [open, reposition]);

  useEffect(() => {
    if (!open) return;
    const handleOutside = (event: MouseEvent | TouchEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (menuRef.current?.contains(target)) return;
      if (anchor?.contains(target)) return;
      onCloseRef.current();
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      const active = document.activeElement;
      const restoreFocus =
        !active || active === document.body || Boolean(menuRef.current?.contains(active));
      onCloseRef.current();
      if (restoreFocus) anchor?.focus();
    };
    const handleScroll = (event: Event) => {
      const target = event.target;
      if (target instanceof Node && menuRef.current?.contains(target)) return;
      reposition();
    };
    const handleResize = () => reposition();

    document.addEventListener('mousedown', handleOutside, true);
    document.addEventListener('touchstart', handleOutside, true);
    document.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('resize', handleResize);
    window.addEventListener('scroll', handleScroll, true);

    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(() => reposition());
      if (menuRef.current) observer.observe(menuRef.current);
      if (anchor) observer.observe(anchor);
    }

    return () => {
      document.removeEventListener('mousedown', handleOutside, true);
      document.removeEventListener('touchstart', handleOutside, true);
      document.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('resize', handleResize);
      window.removeEventListener('scroll', handleScroll, true);
      observer?.disconnect();
    };
  }, [open, anchor, reposition]);

  if (!open) return null;

  const portalTarget =
    (anchor?.closest('.haru-agent-shell') as HTMLElement | null) ?? document.body;
  const style: CSSProperties = position
    ? {
        position: 'fixed',
        top: position.top,
        left: position.left,
        right: 'auto',
        bottom: 'auto',
        maxHeight: position.maxHeight,
        zIndex: 90,
      }
    : {
        position: 'fixed',
        top: 0,
        left: 0,
        right: 'auto',
        bottom: 'auto',
        visibility: 'hidden',
        zIndex: 90,
      };

  return createPortal(
    <div
      ref={menuRef}
      className={`haru-scm-popover-menu haru-scm-sidebar-menu ${className}`.trim()}
      role={role}
      aria-label={ariaLabel}
      style={style}
    >
      {children}
    </div>,
    portalTarget,
  );
}

const PR_FILTER_LABELS: { id: ScmPrFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'open', label: 'Open' },
  { id: 'draft', label: 'Draft' },
  { id: 'review_requested', label: 'Review' },
  { id: 'mine', label: 'Mine' },
  { id: 'merged', label: 'Merged' },
];

export default function ScmSidebar({ onStatusMessage, onOpenNewPrModal }: ScmSidebarProps) {
  const {
    repositories: allRepositories,
    openProjectPaths,
    invalidProjectPaths,
    selectedRepoPath,
    loadingRepos,
    discovering,
    navCounts,
    expandedRepoPaths,
    repoChangedFiles,
    pullRequests,
    loadingPrs,
    prError,
    prFilter,
    connections,
    sectionsOpen,
    activeTabId,
    setSelectedRepoPath,
    toggleSection,
    toggleRepoExpanded,
    setPrFilter,
    openTab,
    loadAll,
    refreshRepo,
    refreshPullRequests,
    refreshConnections,
    openPrInWorkspace,
  } = useScmStore();

  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [branchMenuRepo, setBranchMenuRepo] = useState<string | null>(null);
  const [repoBranches, setRepoBranches] = useState<ScmBranchItem[]>([]);
  const [branchSearch, setBranchSearch] = useState('');
  const [branchLoading, setBranchLoading] = useState(false);
  const [newBranchInput, setNewBranchInput] = useState('');
  const [contextRepo, setContextRepo] = useState<string | null>(null);
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);
  const [githubModalOpen, setGithubModalOpen] = useState(false);
  const [githubAuthStatus, setGithubAuthStatus] = useState<ScmAuthStatus | null>(null);

  const addButtonRef = useRef<HTMLButtonElement | null>(null);
  const branchButtonRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const moreButtonRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const branchLoadIdRef = useRef(0);

  const githubConnection = useMemo(
    () => connections.find((c) => c.provider === 'github' && c.connected) ?? null,
    [connections],
  );

  const filteredPrs = useMemo(() => {
    return pullRequests.filter((pr) => {
      if (prFilter === 'open') return pr.state === 'open' && !pr.draft;
      if (prFilter === 'draft') return pr.draft;
      if (prFilter === 'review_requested') return pr.reviewRequested;
      if (prFilter === 'mine') return pr.authoredByMe;
      if (prFilter === 'merged') return pr.state === 'merged';
      return true;
    });
  }, [pullRequests, prFilter]);

  const repositories = useMemo(
    () => visibleScmRepositories(allRepositories, openProjectPaths, invalidProjectPaths),
    [allRepositories, openProjectPaths, invalidProjectPaths],
  );

  const githubHost = useMemo(
    () =>
      repositories.find((repo) => repo.path === selectedRepoPath)?.providerHost || 'github.com',
    [repositories, selectedRepoPath],
  );

  useEffect(() => {
    let alive = true;
    void Promise.resolve(scmAuthStatus('github', githubHost))
      .then((status) => {
        if (alive) setGithubAuthStatus(status);
      })
      .catch(() => {
        if (alive) setGithubAuthStatus(null);
      });
    return () => {
      alive = false;
    };
  }, [githubHost, connections]);

  const githubConnected = Boolean(githubConnection || githubAuthStatus?.authenticated);
  const githubAccountLabel = githubConnection
    ? `@${githubConnection.account ?? githubConnection.host}`
    : githubAuthStatus?.authenticated
      ? githubAuthStatus.source === 'environment'
        ? 'Environment token'
        : 'System Git credentials'
      : 'Not connected';
  const githubAccountDetail = githubConnected
    ? githubAccountLabel
    : 'Connect to sync pull requests and reviews.';

  const filteredBranches = useMemo(
    () => repoBranches.filter((branch) => branchMatchesSearch(branch, branchSearch)),
    [repoBranches, branchSearch],
  );
  const localBranches = useMemo(
    () => filteredBranches.filter((branch) => !branch.isRemote),
    [filteredBranches],
  );
  const remoteBranches = useMemo(
    () => filteredBranches.filter((branch) => branch.isRemote),
    [filteredBranches],
  );

  const handleAddFolderRepo = async () => {
    setAddMenuOpen(false);
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: 'Add Git Repository' });
      if (typeof picked !== 'string' || !picked) return;
      const added = await scmAddRepository(picked);
      await loadAll(false);
      setSelectedRepoPath(added.path);
      onStatusMessage(`Added repository ${added.name}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleAuthorizeParentFolder = async () => {
    setAddMenuOpen(false);
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: 'Authorize Directory for Repository Discovery',
      });
      if (typeof picked !== 'string' || !picked) return;
      const res = await scmAuthorizeDirectory(picked);
      await loadAll(false);
      onStatusMessage(
        `Authorized directory; discovered ${res.newlyDiscovered} new repository(s).`,
        'success',
      );
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const loadBranchesForMenu = async (repoPath: string) => {
    const requestId = ++branchLoadIdRef.current;
    setBranchLoading(true);
    try {
      const branches = await scmBranches(repoPath);
      if (branchLoadIdRef.current === requestId) {
        setRepoBranches(Array.isArray(branches) ? branches : []);
      }
    } catch {
      if (branchLoadIdRef.current === requestId) setRepoBranches([]);
    } finally {
      if (branchLoadIdRef.current === requestId) setBranchLoading(false);
    }
  };

  const handleOpenBranchMenu = async (repo: ScmRepository) => {
    if (branchMenuRepo === repo.path) {
      setBranchMenuRepo(null);
      return;
    }
    setBranchMenuRepo(repo.path);
    setContextRepo(null);
    setAddMenuOpen(false);
    setNewBranchInput('');
    setBranchSearch('');
    setRepoBranches([]);
    await loadBranchesForMenu(repo.path);
  };

  const handleQuickCheckout = async (repoPath: string, branchName: string) => {
    setBranchMenuRepo(null);
    try {
      await scmCheckout(repoPath, branchName);
      await refreshRepo(repoPath);
      onStatusMessage(`Switched to ${branchName}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleQuickCheckoutRemote = async (repoPath: string, branch: ScmBranchItem) => {
    setBranchMenuRepo(null);
    const { remote, short } = remoteBranchParts(branch);
    try {
      await scmCheckoutRemote(repoPath, branch.fullName || branch.name, short);
      await refreshRepo(repoPath);
      onStatusMessage(`Checked out ${short} tracking ${remote}/${short}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleBranchMenuFetch = async (repo: ScmRepository) => {
    try {
      await scmFetch(repo.path);
      await Promise.all([loadBranchesForMenu(repo.path), refreshRepo(repo.path)]);
      onStatusMessage(`${repo.name}: fetched remote branches`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleGithubConnected = async (conn: ScmProviderConnection) => {
    await refreshConnections();
    await loadAll(false);
    void refreshPullRequests('all');
    onStatusMessage(`Connected GitHub as ${conn.account ? `@${conn.account}` : conn.host}`, 'success');
  };

  const handleQuickCreateBranch = async (repoPath: string) => {
    const clean = newBranchInput.trim();
    if (!clean) return;
    setBranchMenuRepo(null);
    try {
      await scmCreateBranch(repoPath, clean, undefined, true);
      setNewBranchInput('');
      await refreshRepo(repoPath);
      onStatusMessage(`Created and checked out ${clean}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleRepoSync = async (repo: ScmRepository, action: 'fetch' | 'pull' | 'push') => {
    setContextRepo(null);
    try {
      const msg =
        action === 'fetch'
          ? await scmFetch(repo.path)
          : action === 'pull'
            ? await scmPull(repo.path)
            : await scmPush(repo.path);
      await refreshRepo(repo.path);
      onStatusMessage(`${repo.name}: ${msg}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleTogglePin = async (repo: ScmRepository) => {
    setContextRepo(null);
    try {
      await scmPinRepository(repo.id, !repo.pinned);
      await loadAll(false);
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleRemoveTracked = (repo: ScmRepository) => {
    setContextRepo(null);
    setConfirmReq({
      title: `Remove "${repo.name}" from Source Control?`,
      description:
        "This removes the repository from Aleph's tracked list only. Local files and Git history on disk are not deleted.",
      confirmLabel: 'Remove from list',
      danger: false,
      onConfirm: async () => {
        await scmRemoveRepository(repo.id);
        await loadAll(false);
        onStatusMessage(`Removed ${repo.name} from Source Control.`, 'info');
      },
    });
  };

  const openGitNavTab = (kind: ScmTabKind, title: string) => {
    if (!selectedRepoPath) return;
    const id = kind === 'graph' ? 'tab:graph' : `tab:${kind}`;
    openTab({
      id,
      kind,
      title,
      repoPath: selectedRepoPath,
      closable: kind !== 'graph',
    });
  };

  const selectedRepo = repositories.find((r) => r.path === selectedRepoPath);
  const totalSelectedChanges = selectedRepo
    ? selectedRepo.stagedCount +
      selectedRepo.unstagedCount +
      selectedRepo.untrackedCount +
      selectedRepo.conflictedCount
    : 0;

  return (
    <aside className="haru-scm-sidebar" aria-label="Source Control navigation">
      {/* Header */}
      <div className="haru-scm-sidebar-header">
        <span className="haru-scm-sidebar-title">Source Control</span>
        <div className="haru-scm-sidebar-actions">
          <button
            type="button"
            className="haru-scm-icon-btn"
            title="Refresh & discover repositories"
            aria-label="Refresh repositories"
            onClick={() => void loadAll(true)}
            disabled={discovering}
          >
            <PhosphorIcon
              icon={RefreshIcon}
              size={14}
              strokeWidth={1.6}
              color="currentColor"
            />
          </button>
          <button
            ref={addButtonRef}
            type="button"
            className="haru-scm-icon-btn"
            title="Add or authorize repository directory"
            aria-label="Add repository"
            aria-haspopup="menu"
            aria-expanded={addMenuOpen}
            onClick={() => {
              const next = !addMenuOpen;
              setAddMenuOpen(next);
              if (next) {
                setBranchMenuRepo(null);
                setContextRepo(null);
              }
            }}
          >
            <PhosphorIcon icon={Add01Icon} size={14} strokeWidth={1.6} color="currentColor" />
          </button>
          <FloatingMenu
            open={addMenuOpen}
            anchor={addButtonRef.current}
            onClose={() => setAddMenuOpen(false)}
            align="end"
            role="menu"
            ariaLabel="Repository actions"
          >
            <button
              type="button"
              role="menuitem"
              className="haru-scm-menu-item"
              onClick={() => void handleAddFolderRepo()}
            >
              <PhosphorIcon icon={FolderAddIcon} size={13} strokeWidth={1.6} color="currentColor" />
              <span>Add repository...</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="haru-scm-menu-item"
              onClick={() => void handleAuthorizeParentFolder()}
            >
              <PhosphorIcon icon={Globe02Icon} size={13} strokeWidth={1.6} color="currentColor" />
              <span>Authorize folder scan...</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="haru-scm-menu-item"
              onClick={() => {
                setAddMenuOpen(false);
                void loadAll(true);
              }}
            >
              <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.6} color="currentColor" />
              <span>Discover workspace repos</span>
            </button>
          </FloatingMenu>
        </div>
      </div>

      <div className="haru-scm-sidebar-scroll">
        {/* GitHub account connection */}
        <section className="haru-scm-section haru-scm-account-section">
          <div className="haru-scm-gh-card">
            <div className="haru-scm-gh-head">
              <div className="haru-scm-gh-status">
                <span
                  className={`haru-scm-gh-dot ${githubConnected ? 'online' : 'offline'}`}
                  aria-hidden="true"
                />
                <span className="haru-scm-gh-title">GitHub</span>
              </div>
              {githubConnection ? (
                <span className="haru-scm-gh-badge" title={`Connected to ${githubConnection.host}`}>
                  <PhosphorIcon
                    icon={CheckmarkCircle01Icon}
                    size={12}
                    strokeWidth={1.7}
                    color="var(--success)"
                  />
                  Connected
                </span>
              ) : githubAuthStatus?.authenticated ? (
                <span
                  className="haru-scm-gh-badge"
                  title={
                    githubAuthStatus.source === 'environment'
                      ? 'Using GITHUB_TOKEN / GH_TOKEN from the environment'
                      : 'Using credentials from the OS Git credential helper'
                  }
                >
                  <PhosphorIcon
                    icon={CheckmarkCircle01Icon}
                    size={12}
                    strokeWidth={1.7}
                    color="var(--success)"
                  />
                  System auth
                </span>
              ) : (
                <span className="haru-scm-gh-badge haru-scm-gh-badge-muted">Not connected</span>
              )}
            </div>
            <span
              className="haru-scm-gh-sub"
              title={githubConnected ? githubAccountLabel : undefined}
            >
              {githubAccountDetail}
            </span>
            {githubConnection ? null : githubAuthStatus?.authenticated ? (
              <div className="haru-scm-gh-actions">
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs"
                  title="Connect managed GitHub OAuth"
                  onClick={() => setGithubModalOpen(true)}
                >
                  <PhosphorIcon
                    icon={GithubLogoIcon}
                    size={12}
                    strokeWidth={1.7}
                    color="currentColor"
                  />
                  Connect managed
                </button>
              </div>
            ) : (
              <div className="haru-scm-gh-actions">
                <button
                  type="button"
                  className="haru-scm-btn haru-scm-btn-xs haru-scm-btn-primary"
                  onClick={() => setGithubModalOpen(true)}
                >
                  <PhosphorIcon
                    icon={GithubLogoIcon}
                    size={12}
                    strokeWidth={1.7}
                    color="currentColor"
                  />
                  Connect
                </button>
              </div>
            )}
          </div>
        </section>

        {/* Section 1: Repositories */}
        <section className="haru-scm-section">
          <div className="haru-scm-section-bar">
            <button
              type="button"
              className="haru-scm-section-toggle"
              onClick={() => toggleSection('repos')}
              aria-expanded={sectionsOpen.repos}
            >
              <PhosphorIcon
                icon={sectionsOpen.repos ? ArrowDown01Icon : ArrowRight01Icon}
                size={12}
                strokeWidth={1.8}
                color="var(--text-dim)"
              />
              <span>Repositories</span>
              <span className="haru-scm-section-count">{repositories.length}</span>
            </button>
            <button
              type="button"
              className="haru-scm-icon-btn haru-scm-icon-btn-xs"
              title="Add repository"
              aria-label="Add repository folder"
              onClick={() => void handleAddFolderRepo()}
            >
              <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.7} color="currentColor" />
            </button>
          </div>

          {sectionsOpen.repos && (
            <div className="haru-scm-repo-list" role="list">
              {loadingRepos && repositories.length === 0 && (
                <div className="haru-scm-empty-note">Discovering Git repositories...</div>
              )}
              {!loadingRepos && repositories.length === 0 && (
                <div className="haru-scm-empty-note">
                  No tracked repositories yet. Click + to add or scan a directory.
                </div>
              )}
              {repositories.map((repo) => {
                const isSelected = repo.path === selectedRepoPath;
                const isExpanded = !!expandedRepoPaths[repo.path];
                const branchMenuOpen = branchMenuRepo === repo.path;
                const contextMenuOpen = contextRepo === repo.path;
                const dirtyCount =
                  repo.stagedCount +
                  repo.unstagedCount +
                  repo.untrackedCount +
                  repo.conflictedCount;
                const files = repoChangedFiles[repo.path] ?? [];

                return (
                  <div
                    key={repo.id}
                    className={`haru-scm-repo-block ${isSelected ? 'selected' : ''}`}
                    role="listitem"
                  >
                    <div
                      className={`haru-scm-repo-row ${isSelected ? 'selected' : ''}`}
                      onContextMenu={(e) => {
                        e.preventDefault();
                        const next = !contextMenuOpen;
                        setContextRepo(next ? repo.path : null);
                        if (next) {
                          setAddMenuOpen(false);
                          setBranchMenuRepo(null);
                        }
                      }}
                    >
                      <button
                        type="button"
                        className="haru-scm-chevron-btn"
                        aria-label={isExpanded ? `Collapse ${repo.name}` : `Expand ${repo.name}`}
                        aria-expanded={isExpanded}
                        onClick={(e) => {
                          e.stopPropagation();
                          toggleRepoExpanded(repo.path);
                        }}
                      >
                        <PhosphorIcon
                          icon={isExpanded ? ArrowDown01Icon : ArrowRight01Icon}
                          size={11}
                          strokeWidth={1.8}
                          color="var(--text-dim)"
                        />
                      </button>

                      <div className="haru-scm-repo-content">
                        <div className="haru-scm-repo-top">
                          <button
                            type="button"
                            className="haru-scm-repo-main"
                            onClick={() => setSelectedRepoPath(repo.path)}
                            title={repo.path}
                          >
                            <span className="haru-scm-repo-name-wrap">
                              <PhosphorIcon
                                icon={repo.kind === 'worktree' ? GitForkIcon : GitBranchIcon}
                                size={13}
                                strokeWidth={1.6}
                                color={isSelected ? 'var(--accent)' : 'var(--text-dim)'}
                              />
                              <span className="haru-scm-repo-name">{repo.name}</span>
                              {repo.pinned && (
                                <PhosphorIcon
                                  icon={PinIcon}
                                  size={10}
                                  strokeWidth={1.8}
                                  color="var(--accent)"
                                />
                              )}
                              {repo.kind !== 'root' && (
                                <span className="haru-scm-kind-tag">{repo.kind}</span>
                              )}
                            </span>
                          </button>

                          {/* Ahead/Behind + Remote Status + Change Count / Clean */}
                          <div className="haru-scm-repo-badges">
                            {(repo.ahead > 0 || repo.behind > 0) && (
                              <span
                                className="haru-scm-ab-badge"
                                title={`${repo.ahead} ahead, ${repo.behind} behind upstream`}
                              >
                                {repo.ahead > 0 ? `\u2191${repo.ahead}` : ''}
                                {repo.behind > 0 ? `\u2193${repo.behind}` : ''}
                              </span>
                            )}
                            <span
                              className={`haru-scm-remote-dot ${repo.remoteConnected ? 'online' : 'offline'}`}
                              title={
                                repo.remoteUrl
                                  ? `Remote: ${repo.remoteUrl}`
                                  : 'Local repository (no remote)'
                              }
                            />
                            {dirtyCount > 0 ? (
                              <button
                                type="button"
                                className={`haru-scm-count-pill ${repo.conflictedCount > 0 ? 'conflict' : ''}`}
                                title={`${repo.stagedCount} staged, ${repo.unstagedCount + repo.untrackedCount} unstaged${repo.conflictedCount > 0 ? `, ${repo.conflictedCount} conflicted` : ''}`}
                                onClick={() => {
                                  setSelectedRepoPath(repo.path);
                                  openTab({
                                    id: 'tab:changes',
                                    kind: 'changes',
                                    title: 'Changes',
                                    repoPath: repo.path,
                                    badgeCount: dirtyCount,
                                    closable: true,
                                  });
                                }}
                              >
                                {dirtyCount}
                              </button>
                            ) : (
                              <span className="haru-scm-clean-icon" title="Working tree clean">
                                <PhosphorIcon
                                  icon={CheckmarkCircle01Icon}
                                  size={13}
                                  strokeWidth={1.6}
                                  color="var(--text-dim)"
                                />
                              </span>
                            )}

                            <button
                              ref={(element) => {
                                moreButtonRefs.current[repo.path] = element;
                              }}
                              type="button"
                              className="haru-scm-icon-btn haru-scm-icon-btn-xs haru-scm-more-btn"
                              aria-label={`Actions for ${repo.name}`}
                              aria-haspopup="menu"
                              aria-expanded={contextMenuOpen}
                              onClick={(e) => {
                                e.stopPropagation();
                                const next = !contextMenuOpen;
                                setContextRepo(next ? repo.path : null);
                                if (next) {
                                  setAddMenuOpen(false);
                                  setBranchMenuRepo(null);
                                }
                              }}
                            >
                              <PhosphorIcon
                                icon={MoreHorizontalIcon}
                                size={12}
                                strokeWidth={1.6}
                                color="currentColor"
                              />
                            </button>

                            <FloatingMenu
                              open={contextMenuOpen}
                              anchor={moreButtonRefs.current[repo.path] ?? null}
                              onClose={() => setContextRepo(null)}
                              align="end"
                              role="menu"
                              ariaLabel={`Actions for ${repo.name}`}
                            >
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item"
                                onClick={() => {
                                  setContextRepo(null);
                                  setSelectedRepoPath(repo.path);
                                }}
                              >
                                <PhosphorIcon
                                  icon={GitCommitIcon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="currentColor"
                                />
                                <span>Open workspace</span>
                              </button>
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item"
                                onClick={() => void handleRepoSync(repo, 'fetch')}
                              >
                                <PhosphorIcon
                                  icon={RefreshIcon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="currentColor"
                                />
                                <span>Fetch</span>
                              </button>
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item"
                                onClick={() => void handleRepoSync(repo, 'pull')}
                              >
                                <PhosphorIcon
                                  icon={Download01Icon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="currentColor"
                                />
                                <span>Pull</span>
                              </button>
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item"
                                onClick={() => void handleRepoSync(repo, 'push')}
                              >
                                <PhosphorIcon
                                  icon={Upload01Icon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="currentColor"
                                />
                                <span>Push</span>
                              </button>
                              <div className="haru-scm-menu-divider" />
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item"
                                onClick={() => void handleTogglePin(repo)}
                              >
                                <PhosphorIcon
                                  icon={PinIcon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="currentColor"
                                />
                                <span>{repo.pinned ? 'Unpin repository' : 'Pin repository'}</span>
                              </button>
                              <button
                                type="button"
                                role="menuitem"
                                className="haru-scm-menu-item haru-scm-menu-item-danger"
                                onClick={() => handleRemoveTracked(repo)}
                              >
                                <PhosphorIcon
                                  icon={Delete02Icon}
                                  size={12}
                                  strokeWidth={1.6}
                                  color="var(--error)"
                                />
                                <span>Remove from tracked</span>
                              </button>
                            </FloatingMenu>
                          </div>
                        </div>

                        {/* Branch Switcher Pill */}
                        <div className="haru-scm-repo-meta">
                          <button
                            ref={(element) => {
                              branchButtonRefs.current[repo.path] = element;
                            }}
                            type="button"
                            className="haru-scm-branch-pill"
                            onClick={(e) => {
                              e.stopPropagation();
                              void handleOpenBranchMenu(repo);
                            }}
                            title="Switch or create branch"
                            aria-haspopup="dialog"
                            aria-expanded={branchMenuOpen}
                            aria-label={`Branch: ${repo.branch ?? 'HEAD'}. Switch or create branch`}
                          >
                            <span className="haru-scm-branch-pill-text">
                              {repo.branch ?? 'HEAD'}
                            </span>
                            <PhosphorIcon
                              icon={ArrowDown01Icon}
                              size={10}
                              strokeWidth={1.8}
                              color="var(--text-dim)"
                            />
                          </button>

                          <FloatingMenu
                            open={branchMenuOpen}
                            anchor={branchButtonRefs.current[repo.path] ?? null}
                            onClose={() => setBranchMenuRepo(null)}
                            align="start"
                            className="haru-scm-branch-popover"
                            role="dialog"
                            ariaLabel={`Branches for ${repo.name}`}
                          >
                            <div className="haru-scm-branch-create-row">
                              <input
                                type="text"
                                className="haru-scm-mini-input"
                                placeholder="New branch name..."
                                aria-label="New branch name"
                                value={newBranchInput}
                                onChange={(e) => setNewBranchInput(e.target.value)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    void handleQuickCreateBranch(repo.path);
                                  } else if (e.key === 'Escape') {
                                    setBranchMenuRepo(null);
                                  }
                                }}
                                autoFocus
                              />
                              <button
                                type="button"
                                className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                                onClick={() => void handleQuickCreateBranch(repo.path)}
                              >
                                Create
                              </button>
                            </div>
                            <div className="haru-scm-menu-divider" />
                            <div className="haru-scm-branch-tools">
                              <input
                                type="search"
                                className="haru-scm-mini-input"
                                placeholder="Filter branches..."
                                value={branchSearch}
                                onChange={(e) => setBranchSearch(e.target.value)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Escape') setBranchMenuRepo(null);
                                }}
                                aria-label="Filter branches"
                              />
                              <button
                                type="button"
                                className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                                title="Fetch remote branches"
                                aria-label="Fetch remote branches"
                                onClick={() => void handleBranchMenuFetch(repo)}
                              >
                                <PhosphorIcon
                                  icon={RefreshIcon}
                                  size={12}
                                  strokeWidth={1.7}
                                  color="currentColor"
                                />
                              </button>
                            </div>
                            <div className="haru-scm-branch-scroll">
                              {branchLoading && (
                                <div className="haru-scm-empty-inline">Loading branches...</div>
                              )}
                              {!branchLoading && localBranches.length > 0 && (
                                <div className="haru-scm-branch-group-label">Local</div>
                              )}
                              {localBranches.map((b) => (
                                <button
                                  key={b.fullName}
                                  type="button"
                                  className={`haru-scm-menu-item ${b.isCurrent ? 'active' : ''}`}
                                  onClick={() => void handleQuickCheckout(repo.path, b.name)}
                                  title={b.lastCommitSummary || b.name}
                                >
                                  <PhosphorIcon
                                    icon={GitBranchIcon}
                                    size={12}
                                    strokeWidth={1.6}
                                    color={b.isCurrent ? 'var(--accent)' : 'currentColor'}
                                  />
                                  <span className="haru-scm-truncate">{b.name}</span>
                                  {(b.ahead > 0 || b.behind > 0) && (
                                    <span className="haru-scm-branch-ab">
                                      {b.ahead > 0 ? `\u2191${b.ahead}` : ''}
                                      {b.behind > 0 ? `\u2193${b.behind}` : ''}
                                    </span>
                                  )}
                                </button>
                              ))}
                              {!branchLoading && remoteBranches.length > 0 && (
                                <div className="haru-scm-branch-group-label">Remote</div>
                              )}
                              {remoteBranches.map((b) => {
                                const { remote, short } = remoteBranchParts(b);
                                return (
                                  <button
                                    key={b.fullName}
                                    type="button"
                                    className="haru-scm-menu-item"
                                    onClick={() => void handleQuickCheckoutRemote(repo.path, b)}
                                    title={`Checkout ${short} tracking ${remote}/${short}`}
                                  >
                                    <PhosphorIcon
                                      icon={GitBranchIcon}
                                      size={12}
                                      strokeWidth={1.6}
                                      color="currentColor"
                                    />
                                    <span className="haru-scm-truncate">{short}</span>
                                    <span className="haru-scm-branch-tag">{remote}</span>
                                  </button>
                                );
                              })}
                              {!branchLoading &&
                                localBranches.length === 0 &&
                                remoteBranches.length === 0 && (
                                  <div className="haru-scm-empty-inline">No matching branches.</div>
                                )}
                            </div>
                          </FloatingMenu>
                        </div>
                      </div>
                    </div>

                    {/* Expanded nested repo file quick list */}
                    {isExpanded && (
                      <div className="haru-scm-repo-expanded">
                        <div className="haru-scm-repo-submeta">
                          <span>Staged: {repo.stagedCount}</span>
                          <span>Unstaged: {repo.unstagedCount + repo.untrackedCount}</span>
                          {repo.conflictedCount > 0 && (
                            <span className="haru-scm-text-error">
                              Conflicts: {repo.conflictedCount}
                            </span>
                          )}
                        </div>
                        {files.slice(0, 12).map((f) => (
                          <button
                            key={f.path}
                            type="button"
                            className="haru-scm-mini-file-row"
                            onClick={() => {
                              setSelectedRepoPath(repo.path);
                              openTab({
                                id: 'tab:changes',
                                kind: 'changes',
                                title: 'Changes',
                                repoPath: repo.path,
                                badgeCount: dirtyCount,
                                closable: true,
                              });
                            }}
                            title={f.path}
                          >
                            <span
                              className={`haru-scm-file-badge ${f.conflicted ? 'conflicted' : f.staged ? 'staged' : 'unstaged'}`}
                            >
                              {f.conflicted ? 'U' : f.staged ? f.x : f.y}
                            </span>
                            <span className="haru-scm-truncate">{f.path}</span>
                          </button>
                        ))}
                        {files.length === 0 && (
                          <div className="haru-scm-empty-inline">Clean working tree</div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Section 2: Pull Requests (Unified Inbox Across Tracked Repos) */}
        <section className="haru-scm-section">
          <div className="haru-scm-section-bar">
            <button
              type="button"
              className="haru-scm-section-toggle"
              onClick={() => toggleSection('prs')}
              aria-expanded={sectionsOpen.prs}
            >
              <PhosphorIcon
                icon={sectionsOpen.prs ? ArrowDown01Icon : ArrowRight01Icon}
                size={12}
                strokeWidth={1.8}
                color="var(--text-dim)"
              />
              <span>Pull Requests</span>
              <span className="haru-scm-section-count">{filteredPrs.length}</span>
            </button>
            <div className="haru-scm-section-right-actions">
              <button
                type="button"
                className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                title="Refresh pull requests"
                aria-label="Refresh pull requests"
                onClick={() => void refreshPullRequests('all')}
              >
                <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.7} color="currentColor" />
              </button>
              <button
                type="button"
                className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                title="Create pull request"
                aria-label="Create pull request"
                onClick={onOpenNewPrModal}
              >
                <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.7} color="currentColor" />
              </button>
            </div>
          </div>

          {sectionsOpen.prs && (
            <div className="haru-scm-pr-section-body">
              <div
                className="haru-scm-pr-filter-strip"
                role="tablist"
                aria-label="Filter pull requests"
              >
                {PR_FILTER_LABELS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={prFilter === item.id}
                    className={`haru-scm-pr-filter-pill ${prFilter === item.id ? 'active' : ''}`}
                    onClick={() => setPrFilter(item.id)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>

              {loadingPrs && filteredPrs.length === 0 && (
                <div className="haru-scm-empty-note">Syncing pull requests...</div>
              )}
              {!loadingPrs && prError && filteredPrs.length === 0 && (
                <ScmStateCard
                  compact
                  tone="error"
                  icon={Alert02Icon}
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
              {!loadingPrs && !prError && filteredPrs.length === 0 && (
                githubConnected ? (
                  <div className="haru-scm-empty-note">
                    No matching pull requests across tracked repositories.
                  </div>
                ) : (
                  <ScmStateCard
                    compact
                    tone="warning"
                    icon={GithubLogoIcon}
                    title="GitHub OAuth isn't linked"
                    description="Connect GitHub to sync pull requests, reviews and checks."
                  >
                    <button
                      type="button"
                      className="haru-scm-btn haru-scm-btn-xs haru-scm-btn-primary"
                      onClick={() => setGithubModalOpen(true)}
                    >
                      Connect
                    </button>
                  </ScmStateCard>
                )
              )}

              <div className="haru-scm-pr-list" role="list">
                {filteredPrs.map((pr: ScmPullRequestSummary) => {
                  const isMerged = pr.state === 'merged';
                  const isClosed = pr.state === 'closed';
                  const statusTone = isMerged
                    ? 'success'
                    : isClosed
                      ? 'muted'
                      : pr.hasConflicts
                        ? 'error'
                        : pr.draft
                          ? 'muted'
                          : pr.ciStatus === 'failure'
                            ? 'error'
                            : pr.reviewDecision === 'approved' || pr.ciStatus === 'success'
                              ? 'success'
                              : 'warning';
                  const statusLabel = isMerged
                    ? 'Merged'
                    : isClosed
                      ? 'Closed'
                      : pr.hasConflicts
                        ? 'Merge conflicts'
                        : pr.draft
                          ? 'Draft'
                          : pr.reviewDecision === 'review_required'
                            ? 'Review required'
                            : pr.reviewDecision === 'changes_requested'
                              ? 'Changes requested'
                              : pr.ciStatus === 'success'
                                ? 'Checks passed'
                                : pr.ciStatus === 'failure'
                                  ? 'Checks failed'
                                  : pr.reviewDecision === 'approved'
                                    ? 'Approved'
                                    : 'Open';
                  const tabId = `tab:pr:${pr.repoPath}:${pr.number}`;

                  return (
                    <button
                      key={pr.id}
                      type="button"
                      className={`haru-scm-pr-row ${activeTabId === tabId ? 'selected' : ''}`}
                      onClick={() => openPrInWorkspace(pr)}
                      title={`${pr.repoName} #${pr.number} \u2014 ${pr.title}`}
                    >
                      <span className={`haru-scm-pr-provider-icon tone-${statusTone}`}>
                        <PhosphorIcon
                          icon={GitPullRequestIcon}
                          size={13}
                          strokeWidth={1.7}
                          color="currentColor"
                        />
                      </span>
                      <span className="haru-scm-pr-row-text">
                        <span className="haru-scm-pr-row-top">
                          <span className="haru-scm-pr-num">#{pr.number}</span>
                          <span className="haru-scm-pr-title">{pr.title}</span>
                        </span>
                        <span className="haru-scm-pr-row-sub">
                          <span className="haru-scm-pr-repo">{pr.repoName}</span>
                          <span className="haru-scm-dot-sep" aria-hidden="true">
                            {'\u00b7'}
                          </span>
                          <span className={`haru-scm-status-text tone-${statusTone}`}>
                            {statusLabel}
                          </span>
                        </span>
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </section>

        {/* Section 3: Git Navigation */}
        <section className="haru-scm-section">
          <div className="haru-scm-section-bar">
            <button
              type="button"
              className="haru-scm-section-toggle"
              onClick={() => toggleSection('git')}
              aria-expanded={sectionsOpen.git}
            >
              <PhosphorIcon
                icon={sectionsOpen.git ? ArrowDown01Icon : ArrowRight01Icon}
                size={12}
                strokeWidth={1.8}
                color="var(--text-dim)"
              />
              <span>Git</span>
            </button>
          </div>

          {sectionsOpen.git && (
            <nav className="haru-scm-git-nav" aria-label="Git repository sections">
              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:graph' ? 'active' : ''}`}
                onClick={() => openGitNavTab('graph', 'Commit Graph')}
              >
                <PhosphorIcon icon={GitCommitIcon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Commit Graph</span>
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:changes' ? 'active' : ''}`}
                onClick={() => openGitNavTab('changes', 'Changes')}
              >
                <PhosphorIcon icon={GitCompareIcon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Changes</span>
                {totalSelectedChanges > 0 && (
                  <span className="haru-scm-nav-badge">{totalSelectedChanges}</span>
                )}
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:branches' ? 'active' : ''}`}
                onClick={() => openGitNavTab('branches', 'Branches')}
              >
                <PhosphorIcon icon={GitBranchIcon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Branches</span>
                {navCounts && <span className="haru-scm-nav-badge">{navCounts.branches}</span>}
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:stashes' ? 'active' : ''}`}
                onClick={() => openGitNavTab('stashes', 'Stashes')}
              >
                <PhosphorIcon icon={Layers01Icon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Stashes</span>
                {navCounts && <span className="haru-scm-nav-badge">{navCounts.stashes}</span>}
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:tags' ? 'active' : ''}`}
                onClick={() => openGitNavTab('tags', 'Tags')}
              >
                <PhosphorIcon icon={Tag01Icon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Tags</span>
                {navCounts && <span className="haru-scm-nav-badge">{navCounts.tags}</span>}
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:worktrees' ? 'active' : ''}`}
                onClick={() => openGitNavTab('worktrees', 'Worktrees')}
              >
                <PhosphorIcon icon={GitForkIcon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Worktrees</span>
                {navCounts && <span className="haru-scm-nav-badge">{navCounts.worktrees}</span>}
              </button>

              <button
                type="button"
                className={`haru-scm-git-nav-item ${activeTabId === 'tab:remotes' ? 'active' : ''}`}
                onClick={() => openGitNavTab('remotes', 'Remotes')}
              >
                <PhosphorIcon icon={Globe02Icon} size={14} strokeWidth={1.6} color="currentColor" />
                <span className="haru-scm-git-nav-label">Remotes</span>
                {navCounts && <span className="haru-scm-nav-badge">{navCounts.remotes}</span>}
              </button>
            </nav>
          )}
        </section>
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
      <GitHubConnectModal
        open={githubModalOpen}
        onClose={() => setGithubModalOpen(false)}
        onConnected={(conn) => void handleGithubConnected(conn)}
      />
    </aside>
  );
}
