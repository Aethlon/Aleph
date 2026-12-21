import { create } from 'zustand';
import {
  scmAddRepository,
  scmBranches,
  scmChangedFiles,
  scmDiscoverRepositories,
  scmListProviderConnections,
  scmListPullRequests,
  scmListRepositories,
  scmNavigationCounts,
  type ScmFileChange,
  type ScmNavigationCounts,
  type ScmProviderConnection,
  type ScmPullRequestSummary,
  type ScmRepository,
} from '../../lib/api/scm';

export type ScmTabKind =
  | 'graph'
  | 'changes'
  | 'pr'
  | 'branches'
  | 'stashes'
  | 'tags'
  | 'worktrees'
  | 'remotes'
  | 'compare';

export interface ScmWorkspaceTab {
  id: string;
  kind: ScmTabKind;
  title: string;
  repoPath: string;
  prNumber?: number;
  badgeCount?: number;
  closable?: boolean;
  compareBase?: string;
  compareHead?: string;
}

export type ScmPrFilter = 'all' | 'open' | 'draft' | 'review_requested' | 'mine' | 'merged';

interface ScmStoreState {
  repositories: ScmRepository[];
  selectedRepoPath: string | null;
  authorizedRoots: string[];
  loadingRepos: boolean;
  discovering: boolean;
  repoError: string | null;

  navCounts: ScmNavigationCounts | null;
  expandedRepoPaths: Record<string, boolean>;
  repoChangedFiles: Record<string, ScmFileChange[]>;
  /** Project paths already probed for git registration this session. */
  projectScmAttempts: string[];
  /** Projects currently open in the rail; drives the visible repository list. */
  openProjectPaths: string[];
  /** Open projects whose path could not be read as a git repository. */
  invalidProjectPaths: string[];
  /** Open projects whose git status has been read successfully this session. */
  validatedProjectPaths: string[];

  pullRequests: ScmPullRequestSummary[];
  loadingPrs: boolean;
  prError: string | null;
  prFilter: ScmPrFilter;

  connections: ScmProviderConnection[];

  sectionsOpen: {
    repos: boolean;
    prs: boolean;
    git: boolean;
  };

  tabs: ScmWorkspaceTab[];
  activeTabId: string;

  branchFilter: string; // '__all__' or branch/ref name
  commitSearch: string;
  includeMerges: boolean;
  selectedCommitSha: string | null;
  workspaceExpanded: boolean;

  setSelectedRepoPath: (path: string | null) => void;
  toggleSection: (sec: 'repos' | 'prs' | 'git') => void;
  toggleRepoExpanded: (path: string) => void;
  setPrFilter: (filter: ScmPrFilter) => void;
  setBranchFilter: (branch: string) => void;
  setCommitSearch: (q: string) => void;
  setIncludeMerges: (v: boolean) => void;
  setSelectedCommitSha: (sha: string | null) => void;
  setWorkspaceExpanded: (v: boolean) => void;

  openTab: (tab: Omit<ScmWorkspaceTab, 'closable'> & { closable?: boolean }) => void;
  closeTab: (id: string) => void;
  setActiveTabId: (id: string) => void;

  loadAll: (withDiscovery?: boolean) => Promise<void>;
  ensureProjectRepositories: (paths: string[], preferred?: string | null) => Promise<void>;
  hydrateRepository: (path: string) => Promise<void>;
  refreshRepo: (repoPath?: string) => Promise<void>;
  refreshPullRequests: (state?: string) => Promise<void>;
  refreshConnections: () => Promise<void>;

  openCommitInWorkspace: (repoPath: string, sha: string) => void;
  openPrInWorkspace: (pr: ScmPullRequestSummary) => void;
  openCompareInWorkspace: (repoPath: string, base?: string, head?: string) => void;
}

const STORAGE_SELECTED_REPO = 'haru-scm-selected-repo';

function canonicalRepoKey(value: string): string {
  return value.replace(/\\/g, '/').toLowerCase().replace(/\/+$/, '');
}

/** Instant placeholder for an open project while the registry scans. */
function projectRepository(path: string): ScmRepository {
  const parts = path.split(/[/\\]/).filter(Boolean);
  return {
    id: `project:${canonicalRepoKey(path)}`,
    path,
    name: parts[parts.length - 1] ?? path,
    parentRepoPath: null,
    kind: 'root',
    pinned: false,
    autoDiscovered: false,
    branch: null,
    headSha: null,
    ahead: 0,
    behind: 0,
    stagedCount: 0,
    unstagedCount: 0,
    untrackedCount: 0,
    conflictedCount: 0,
    clean: true,
    remoteName: null,
    remoteUrl: null,
    remoteConnected: false,
    providerKind: null,
    providerHost: null,
    providerOwner: null,
    providerRepo: null,
    lastSyncedMs: 0,
  };
}

function readStoredSelectedRepo(): string | null {
  try {
    return localStorage.getItem(STORAGE_SELECTED_REPO);
  } catch {
    return null;
  }
}

export function visibleScmRepositories(
  repositories: ScmRepository[],
  openProjectPaths: string[],
  invalidProjectPaths: string[] = [],
): ScmRepository[] {
  if (openProjectPaths.length === 0) return repositories;
  const open = new Set(openProjectPaths.map(canonicalRepoKey));
  const invalid = new Set(invalidProjectPaths.map(canonicalRepoKey));
  return repositories.filter(
    (repo) =>
      !invalid.has(canonicalRepoKey(repo.path)) &&
      (!repo.autoDiscovered || repo.pinned || open.has(canonicalRepoKey(repo.path))),
  );
}

export const useScmStore = create<ScmStoreState>((set, get) => ({
  repositories: [],
  selectedRepoPath: readStoredSelectedRepo(),
  authorizedRoots: [],
  loadingRepos: false,
  discovering: false,
  repoError: null,

  navCounts: null,
  expandedRepoPaths: {},
  repoChangedFiles: {},
  projectScmAttempts: [],
  openProjectPaths: [],
  invalidProjectPaths: [],
  validatedProjectPaths: [],

  pullRequests: [],
  loadingPrs: false,
  prError: null,
  prFilter: 'all',

  connections: [],

  sectionsOpen: {
    repos: true,
    prs: true,
    git: true,
  },

  tabs: [
    {
      id: 'tab:changes',
      kind: 'changes',
      title: 'Changes',
      repoPath: readStoredSelectedRepo() ?? '',
      closable: true,
    },
    {
      id: 'tab:graph',
      kind: 'graph',
      title: 'Commit Graph',
      repoPath: readStoredSelectedRepo() ?? '',
      closable: false,
    },
  ],
  activeTabId: 'tab:changes',

  branchFilter: '__all__',
  commitSearch: '',
  includeMerges: true,
  selectedCommitSha: null,
  workspaceExpanded: true,

  setSelectedRepoPath: (path) => {
    try {
      if (path) localStorage.setItem(STORAGE_SELECTED_REPO, path);
      else localStorage.removeItem(STORAGE_SELECTED_REPO);
    } catch {
      /* ignore */
    }
    const repo = get().repositories.find((r) => r.path === path);
    set((state) => {
      const updatedTabs = state.tabs.map((t) => {
        if (t.kind === 'changes') {
          const total = repo
            ? repo.stagedCount + repo.unstagedCount + repo.untrackedCount + repo.conflictedCount
            : 0;
          return { ...t, repoPath: path ?? '', badgeCount: total };
        }
        if (t.kind !== 'pr') {
          return { ...t, repoPath: path ?? '' };
        }
        return t;
      });
      return {
        selectedRepoPath: path,
        branchFilter: '__all__',
        selectedCommitSha: null,
        tabs: updatedTabs,
      };
    });
    if (path) {
      void get().refreshRepo(path);
    }
  },

  toggleSection: (sec) =>
    set((s) => ({
      sectionsOpen: { ...s.sectionsOpen, [sec]: !s.sectionsOpen[sec] },
    })),

  toggleRepoExpanded: (path) => {
    const currently = !!get().expandedRepoPaths[path];
    set((s) => ({
      expandedRepoPaths: { ...s.expandedRepoPaths, [path]: !currently },
    }));
    if (!currently) {
      void scmChangedFiles(path)
        .then((files) =>
          set((s) => ({
            repoChangedFiles: { ...s.repoChangedFiles, [path]: files },
          })),
        )
        .catch(() => {});
    }
  },

  setPrFilter: (prFilter) => set({ prFilter }),
  setBranchFilter: (branchFilter) => set({ branchFilter }),
  setCommitSearch: (commitSearch) => set({ commitSearch }),
  setIncludeMerges: (includeMerges) => set({ includeMerges }),
  setSelectedCommitSha: (selectedCommitSha) => set({ selectedCommitSha }),
  setWorkspaceExpanded: (workspaceExpanded) => set({ workspaceExpanded }),

  openTab: (incoming) =>
    set((state) => {
      const repoPath = incoming.repoPath || state.selectedRepoPath || '';
      const full: ScmWorkspaceTab = {
        ...incoming,
        repoPath,
        closable: incoming.closable ?? incoming.kind !== 'graph',
      };
      const existing = state.tabs.find((t) => t.id === full.id);
      if (existing) {
        return {
          activeTabId: existing.id,
          tabs: state.tabs.map((t) => (t.id === existing.id ? { ...t, ...full } : t)),
        };
      }
      return {
        tabs: [...state.tabs, full],
        activeTabId: full.id,
      };
    }),

  closeTab: (id) =>
    set((state) => {
      const target = state.tabs.find((t) => t.id === id);
      if (!target || target.closable === false) return state;
      const nextTabs = state.tabs.filter((t) => t.id !== id);
      const nextActive =
        state.activeTabId === id
          ? (nextTabs[nextTabs.length - 1]?.id ?? 'tab:graph')
          : state.activeTabId;
      return { tabs: nextTabs, activeTabId: nextActive };
    }),

  setActiveTabId: (activeTabId) => set({ activeTabId }),

  loadAll: async (withDiscovery = false) => {
    set({
      loadingRepos: true,
      discovering: withDiscovery,
      repoError: null,
    });
    try {
      const repos = withDiscovery
        ? (await scmDiscoverRepositories()).repositories
        : await scmListRepositories();

      const finalRepos = repos;
      if (!withDiscovery && finalRepos.length === 0) {
        // Do not scan the whole workstation just because the registry is
        // empty. ScmView seeds the repositories that are actually open; the
        // explicit "Discover workspace repositories" action still scans.
        set({ loadingRepos: false, discovering: false });
      }

      const prevSel = get().selectedRepoPath;
      const chosen = prevSel ?? finalRepos[0]?.path ?? null;

      set((state) => ({
        repositories: finalRepos,
        selectedRepoPath: chosen,
        loadingRepos: false,
        discovering: false,
        tabs: state.tabs.map((t) =>
          t.kind !== 'pr' ? { ...t, repoPath: chosen ?? '' } : t,
        ),
      }));

      if (chosen) {
        void get().refreshRepo(chosen);
      }
      // The registry read is intentionally light; branch/counts arrive per
      // repository without holding up the list or the rest of the app.
      for (const repo of finalRepos) {
        if (repo.path !== chosen) void get().hydrateRepository(repo.path);
      }

      // Warm PR cache first, then sync network cleanly
      void scmListPullRequests('all', true)
        .then((cached) => {
          if (cached.length > 0 && get().pullRequests.length === 0) {
            set({ pullRequests: cached });
          }
        })
        .catch(() => {});
      void get().refreshPullRequests('all');
      void get().refreshConnections();
    } catch (e) {
      set({
        loadingRepos: false,
        discovering: false,
        repoError: e instanceof Error ? e.message : String(e),
      });
    }
  },

  /**
   * Fill one repository row after the light registry read: branch, ahead /
   * behind and working-tree counts. Kept per repo so a slow giant checkout
   * never delays the rest of the Source Control list.
   */
  hydrateRepository: async (path) => {
    const key = canonicalRepoKey(path);
    try {
      const [files, branches] = await Promise.all([
        scmChangedFiles(path),
        scmBranches(path).catch(() => []),
      ]);
      const counts = files.reduce(
        (acc, file) => {
          if (file.conflicted) acc.conflicted += 1;
          else if (file.untracked) acc.untracked += 1;
          else if (file.staged && file.unstaged) acc.unstaged += 1;
          else if (file.staged) acc.staged += 1;
          else acc.unstaged += 1;
          return acc;
        },
        { staged: 0, unstaged: 0, untracked: 0, conflicted: 0 },
      );
      const currentBranch = branches.find((branch) => branch.isCurrent);
      set((state) => ({
        repositories: state.repositories.map((repo) =>
          canonicalRepoKey(repo.path) === key
            ? {
                ...repo,
                branch: currentBranch?.name ?? (branches.length ? null : repo.branch),
                headSha: currentBranch?.targetSha ?? repo.headSha,
                ahead: currentBranch?.ahead ?? repo.ahead,
                behind: currentBranch?.behind ?? repo.behind,
                stagedCount: counts.staged,
                unstagedCount: counts.unstaged,
                untrackedCount: counts.untracked,
                conflictedCount: counts.conflicted,
                clean:
                  counts.staged + counts.unstaged + counts.untracked + counts.conflicted === 0,
              }
            : repo,
        ),
        repoChangedFiles: { ...state.repoChangedFiles, [path]: files },
        tabs: state.tabs.map((t) =>
          t.kind === 'changes' && t.repoPath === path ? { ...t, badgeCount: files.length } : t,
        ),
      }));
    } catch {
      /* keep the light row; a dead path is handled by validation */
    }
  },

  /**
   * Make the repositories the user actually has open visible in SCM. The
   * backend registry only contains folders that were explicitly added or
   * discovered; seeding from the project list keeps Source Control aligned
   * with the rail instead of showing an empty workspace.
   */
  ensureProjectRepositories: async (paths, preferred) => {
    const key = canonicalRepoKey;
    const attempted = new Set(get().projectScmAttempts);
    const known = new Set(get().repositories.map((repo) => key(repo.path)));
    const projects = [...new Set(paths.map((p) => p.trim()).filter(Boolean))];
    const missing = projects.filter((path) => !known.has(key(path)));
    set({ openProjectPaths: projects });

    // Render the open projects immediately. The registry/inspection pass can
    // be slow (large monorepos, network worktrees); waiting for it must never
    // leave Source Control looking empty.
    if (missing.length > 0) {
      set((state) => ({
        repositories: [...state.repositories, ...missing.map(projectRepository)],
        projectScmAttempts: [...new Set([...state.projectScmAttempts, ...missing.map(key)])],
      }));
      for (const path of missing) {
        if (attempted.has(key(path))) continue;
        void scmAddRepository(path).catch(() => {
          /* not a git repo, or the folder disappeared: skip it */
        });
        void get().hydrateRepository(path);
      }
    }

    const repos = get().repositories;
    const current = get().selectedRepoPath;
    const currentIsOpen =
      !!current && projects.some((path) => key(path) === key(current));
    const currentRepo = current ? repos.find((repo) => key(repo.path) === key(current)) : undefined;
    const currentValidated =
      !!current && get().validatedProjectPaths.some((path) => key(path) === key(current));
    if (
      current &&
      (!currentRepo ||
        get().invalidProjectPaths.some((path) => key(path) === key(current)) ||
        (currentIsOpen && !currentValidated))
    ) {
      // Never point the graph at a project until its git status has been read.
      // A deleted temp project otherwise renders a NotFound error before the
      // validator can switch to a healthy repository.
      get().setSelectedRepoPath(null);
    }

    // Prefer the current project, but never keep pointing at a path that no
    // longer exists. The first project whose git status can be read wins.
    void (async () => {
      const candidates = [...new Set([preferred, ...projects].filter((p): p is string => Boolean(p)))];
      let firstValid: string | null = null;
      for (const path of candidates) {
        try {
          await scmChangedFiles(path);
          set((state) => ({
            invalidProjectPaths: state.invalidProjectPaths.filter(
              (value) => key(value) !== key(path),
            ),
            validatedProjectPaths: [...new Set([...state.validatedProjectPaths, path])],
          }));
          if (!firstValid) firstValid = path;
        } catch {
          set((state) => ({
            invalidProjectPaths: [...new Set([...state.invalidProjectPaths, path])],
          }));
          /* missing folder or not a git repo: try the next open project */
        }
      }
      if (firstValid && key(get().selectedRepoPath ?? '') !== key(firstValid)) {
        get().setSelectedRepoPath(firstValid);
      }
    })();
  },

  refreshRepo: async (repoPath) => {
    const target = repoPath ?? get().selectedRepoPath;
    if (!target) return;
    try {
      const [counts] = await Promise.all([
        scmNavigationCounts(target),
        get().hydrateRepository(target),
      ]);
      if (target === get().selectedRepoPath) set({ navCounts: counts });
    } catch {
      /* non-fatal refresh error */
    }
  },

  refreshPullRequests: async (stateFilter = 'open') => {
    set({ loadingPrs: true, prError: null });
    try {
      const prs = await scmListPullRequests(stateFilter, false);
      set({ pullRequests: prs, loadingPrs: false });
    } catch (e) {
      set({
        loadingPrs: false,
        prError: e instanceof Error ? e.message : String(e),
      });
    }
  },

  refreshConnections: async () => {
    try {
      const connections = await scmListProviderConnections();
      set({ connections });
    } catch {
      /* ignore */
    }
  },

  openCommitInWorkspace: (repoPath, sha) => {
    get().setSelectedRepoPath(repoPath);
    get().openTab({
      id: 'tab:graph',
      kind: 'graph',
      title: 'Commit Graph',
      repoPath,
      closable: false,
    });
    set({ selectedCommitSha: sha });
  },

  openPrInWorkspace: (pr) => {
    get().setSelectedRepoPath(pr.repoPath);
    get().openTab({
      id: `tab:pr:${pr.repoPath}:${pr.number}`,
      kind: 'pr',
      title: `Pull Request #${pr.number}`,
      repoPath: pr.repoPath,
      prNumber: pr.number,
      closable: true,
    });
  },

  openCompareInWorkspace: (repoPath, base, head) => {
    get().setSelectedRepoPath(repoPath);
    get().openTab({
      id: 'tab:compare',
      kind: 'compare',
      title: 'Compare Branches',
      repoPath,
      compareBase: base,
      compareHead: head,
      closable: true,
    });
  },
}));
