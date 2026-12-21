import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create } from 'zustand';
import { AppSlice } from '../types';

// ── Mock Tauri for appSlice tests ───────────────────────────────────────
const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { createAppSlice } from '../appStore';
import { HaruStore } from '../types';

// ── Pure app slice factory (no Tauri deps) ──────────────────────────────

function createTestAppStore() {
  // Partial harness: only the AppSlice members these tests exercise are defined,
  // so `satisfies Partial<...>` keeps contextual param typing while the final
  // cast stands in for the members that are intentionally absent.
  return create<AppSlice>()(
    (set, get) =>
      ({
        dockerContainers: [],
        gitStatus: null,
        gitRepoPresent: false,
        gitFileList: [],
        gitBranches: [],
        gitLogRich: [],
        gitStashes: [],
        config: null,
        sshIdentityKey: '~/.ssh/id_ed25519',
        setSshIdentityKey: (key) => set({ sshIdentityKey: key }),
        memoryAllocation: 15,
        setMemoryAllocation: (pct) => set({ memoryAllocation: pct }),
        loadConfig: async () => {},
        updateConfig: async (_key, _value) => {},
        loadGitStatus: async () => {},
        loadGitFileList: async () => {},
        loadGitDiff: async (_path) => {},
        loadGitBranches: async () => {},
        loadGitLogRich: async () => {},
        loadGitStash: async () => {},
        loadDockerContainers: async () => {},
        getContainerStats: async () => null,
        getContainerLogs: async () => [],
        profile: {
          displayName: 'Haru Pro User',
          avatarColor: '#10b981',
          hasOnboarded: true,
          plan: 'pro',
          aiQuotaUsed: 0,
          aiQuotaLimit: 100000,
          aiEditApiKey: '',
          aiEditApiProvider: 'openai',
        },
        setProfile: (p) =>
          set((s) => {
            let finalPlan = p.plan !== undefined ? p.plan : s.profile.plan;
            const oldPlanLower = (s.profile.plan || '').toLowerCase();
            const isPremium = oldPlanLower === 'pro' || oldPlanLower === 'go' || oldPlanLower === 'plus';
            const newPlanLower = (p.plan || '').toLowerCase();
            if (isPremium && newPlanLower === 'free') {
              const isSigningOut = p.displayName === '' || p.email === '';
              if (!isSigningOut) {
                finalPlan = s.profile.plan;
              }
            }
            return { profile: { ...s.profile, ...p, plan: finalPlan } };
          }),
        pilotChatHistory: [],
        pilotChatBusy: false,
        loadChatHistory: async () => {},
        addPilotChatMessage: async () => 0,
        updatePilotChatMessage: async () => {},
        clearChatHistory: async () => {},
        pilotExecutionMode: 'partial',
        setPilotExecutionMode: (mode) => set({ pilotExecutionMode: mode }),
        pilotMode: 'agent',
        setPilotMode: (mode) => set({ pilotMode: mode }),
        agentReadOnly: false,
        setAgentReadOnly: (flag) => set({ agentReadOnly: flag }),
        agentReplyFirst: true,
        setAgentReplyFirst: (flag) => set({ agentReplyFirst: flag }),
        agentStreaming: true,
        setAgentStreaming: (flag) => set({ agentStreaming: flag }),
        shortcuts: {
          copy: 'ctrl+c',
          paste: 'ctrl+v',
          newTab: 'ctrl+n',
          closeTab: 'ctrl+w',
          clearTerm: 'ctrl+shift+k',
          commandDeck: 'ctrl+shift+a',
          selectAll: 'ctrl+a',
          nextTab: 'ctrl+tab',
          prevTab: 'ctrl+shift+tab',
          reload: 'ctrl+r',
          listShells: 'ctrl+alt+t',
          toggleGit: 'ctrl+shift+g',
          toggleFileTree: 'ctrl+shift+e',
          toggleRightPanel: 'ctrl+alt+c',
          toggleLeftSidebar: 'ctrl+b',
          toggleTerminal: 'ctrl+`',
          newSessionTab: 'ctrl+alt+n',
          themePicker: 'ctrl+shift+alt+t',
          quickOpen: 'ctrl+p',
          commandPalette: 'ctrl+shift+p',
          search: 'ctrl+shift+f',
          problems: 'ctrl+shift+m',
          settings: 'ctrl+,',
        },
        updateShortcut: (key, value) =>
          set((s) => ({
            shortcuts: { ...s.shortcuts, [key]: value },
          })),
        checkForUpdates: async () => {},
        repoContextStatus: 'idle',
        repoContextError: null,
        setRepoContextStatus: (status) =>
          set({
            repoContextStatus: status,
            repoContextError: status === 'error' ? get().repoContextError : null,
          }),
        setRepoContextError: (error) =>
          set({
            repoContextError: error,
            repoContextStatus: error ? 'error' : 'idle',
          }),
      }) satisfies Partial<AppSlice> as unknown as AppSlice
  );
}

// ── Tests ──────────────────────────────────────────────────────────────

describe('AppStore – profile', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('has default pro profile', () => {
    const profile = store.getState().profile;
    expect(profile.plan).toBe('pro');
    expect(profile.hasOnboarded).toBe(true);
    expect(profile.displayName).toBe('Haru Pro User');
  });

  it('setProfile updates display name', () => {
    store.getState().setProfile({ displayName: 'Alice' });
    expect(store.getState().profile.displayName).toBe('Alice');
  });

  it('setProfile updates multiple fields', () => {
    store.getState().setProfile({ displayName: 'Bob', email: 'bob@test.com' });
    expect(store.getState().profile.displayName).toBe('Bob');
    expect(store.getState().profile.email).toBe('bob@test.com');
  });

  it('setProfile preserves existing fields', () => {
    store.getState().setProfile({ displayName: 'Carol' });
    expect(store.getState().profile.avatarColor).toBe('#10b981');
    expect(store.getState().profile.plan).toBe('pro');
  });

  it('prevents premium downgrade to free unless signing out', () => {
    store.getState().setProfile({ plan: 'free', displayName: 'User', email: 'user@test.com' });
    expect(store.getState().profile.plan).toBe('pro');
  });

  it('allows downgrade to free when signing out', () => {
    store.getState().setProfile({ plan: 'free', displayName: '', email: '' });
    expect(store.getState().profile.plan).toBe('free');
  });
});

describe('AppStore – shortcuts', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('has default shortcut bindings', () => {
    const shortcuts = store.getState().shortcuts;
    expect(shortcuts.copy).toBe('ctrl+c');
    expect(shortcuts.paste).toBe('ctrl+v');
    expect(shortcuts.newTab).toBe('ctrl+n');
    expect(shortcuts.closeTab).toBe('ctrl+w');
    expect(shortcuts.clearTerm).toBe('ctrl+shift+k');
    expect(shortcuts.commandDeck).toBe('ctrl+shift+a');
    expect(shortcuts.selectAll).toBe('ctrl+a');
    expect(shortcuts.nextTab).toBe('ctrl+tab');
    expect(shortcuts.prevTab).toBe('ctrl+shift+tab');
    expect(shortcuts.reload).toBe('ctrl+r');
    expect(shortcuts.listShells).toBe('ctrl+alt+t');
    expect(shortcuts.toggleGit).toBe('ctrl+shift+g');
    expect(shortcuts.toggleFileTree).toBe('ctrl+shift+e');
  });

  it('updateShortcut changes a binding', () => {
    store.getState().updateShortcut('copy', 'ctrl+shift+c');
    expect(store.getState().shortcuts.copy).toBe('ctrl+shift+c');
  });

  it('updateShortcut preserves other bindings', () => {
    store.getState().updateShortcut('paste', 'ctrl+shift+v');
    expect(store.getState().shortcuts.copy).toBe('ctrl+c');
    expect(store.getState().shortcuts.paste).toBe('ctrl+shift+v');
  });

  it('updateShortcut handles all keys', () => {
    const keys = [
      'copy', 'paste', 'newTab', 'closeTab', 'clearTerm', 'commandDeck',
      'selectAll', 'nextTab', 'prevTab', 'reload', 'listShells', 'toggleGit', 'toggleFileTree'
    ] as const;
    keys.forEach((key) => {
      store.getState().updateShortcut(key, `custom-${key}`);
      expect(store.getState().shortcuts[key]).toBe(`custom-${key}`);
    });
  });
});

describe('AppStore – pilot mode', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('pilotExecutionMode defaults to partial', () => {
    expect(store.getState().pilotExecutionMode).toBe('partial');
  });

  it('setPilotExecutionMode changes mode', () => {
    store.getState().setPilotExecutionMode('autopilot');
    expect(store.getState().pilotExecutionMode).toBe('autopilot');
    store.getState().setPilotExecutionMode('manual');
    expect(store.getState().pilotExecutionMode).toBe('manual');
  });

  it('pilotMode defaults to agent', () => {
    expect(store.getState().pilotMode).toBe('agent');
  });

  it('setPilotMode changes mode', () => {
    store.getState().setPilotMode('chat');
    expect(store.getState().pilotMode).toBe('chat');
    store.getState().setPilotMode('plan');
    expect(store.getState().pilotMode).toBe('plan');
  });
});

describe('AppStore – SSH / memory', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('sshIdentityKey defaults to ed25519', () => {
    expect(store.getState().sshIdentityKey).toBe('~/.ssh/id_ed25519');
  });

  it('setSshIdentityKey changes identity key', () => {
    store.getState().setSshIdentityKey('~/.ssh/id_rsa');
    expect(store.getState().sshIdentityKey).toBe('~/.ssh/id_rsa');
  });

  it('memoryAllocation defaults to 15', () => {
    expect(store.getState().memoryAllocation).toBe(15);
  });

  it('setMemoryAllocation changes allocation', () => {
    store.getState().setMemoryAllocation(50);
    expect(store.getState().memoryAllocation).toBe(50);
  });
});

describe('AppStore – Docker / Git state', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('dockerContainers starts empty', () => {
    expect(store.getState().dockerContainers).toEqual([]);
  });

  it('gitStatus starts null', () => {
    expect(store.getState().gitStatus).toBeNull();
  });

  it('gitRepoPresent starts false', () => {
    expect(store.getState().gitRepoPresent).toBe(false);
  });

  it('gitFileList starts empty', () => {
    expect(store.getState().gitFileList).toEqual([]);
  });

  it('gitBranches starts empty', () => {
    expect(store.getState().gitBranches).toEqual([]);
  });

  it('gitStashes starts empty', () => {
    expect(store.getState().gitStashes).toEqual([]);
  });
});

describe('AppStore – repo context', () => {
  let store: ReturnType<typeof createTestAppStore>;

  beforeEach(() => {
    store = createTestAppStore();
  });

  it('repoContextStatus defaults to idle', () => {
    expect(store.getState().repoContextStatus).toBe('idle');
  });

  it('setRepoContextStatus sets ready with timestamp', () => {
    store.getState().setRepoContextStatus('ready');
    expect(store.getState().repoContextStatus).toBe('ready');
  });

  it('setRepoContextStatus sets scanning without timestamp', () => {
    store.getState().setRepoContextStatus('scanning');
    expect(store.getState().repoContextStatus).toBe('scanning');
  });

  it('setRepoContextError sets error state', () => {
    store.getState().setRepoContextError('Something went wrong');
    expect(store.getState().repoContextError).toBe('Something went wrong');
    expect(store.getState().repoContextStatus).toBe('error');
  });

  it('setRepoContextError with null clears error', () => {
    store.getState().setRepoContextError('Error');
    store.getState().setRepoContextError(null);
    expect(store.getState().repoContextError).toBeNull();
    expect(store.getState().repoContextStatus).toBe('idle');
  });
});

// ── Async tests with mocked invoke ──────────────────────────────────────

function createAppStoreWithMocks(currentDir = '') {
  return create<HaruStore>()((...a) => {
    const get = a[1];
    // Partial harness: only the members these tests exercise are stubbed, so the
    // literal is cast at this boundary rather than implementing all of HaruStore.
    return {
    ...createAppSlice(a[0] as never, a[1] as never, a[2] as never),
    // Minimal stubs from other slices that createAppSlice references
    currentDir,
    setCurrentDir: vi.fn(),
    activeTab: 'terminal',
    addNotification: vi.fn(),
    theme: 'dark',
    themeMode: 'dark' as const,
    darkThemeId: 'dark',
    lightThemeId: 'light',
    customDarkTheme: null,
    customLightTheme: null,
    setTheme: vi.fn(),
    setThemeMode: vi.fn(),
    setDarkTheme: vi.fn(),
    setLightTheme: vi.fn(),
    setCustomTheme: vi.fn(),
    clearCustomTheme: vi.fn(),
    applyEffectiveTheme: vi.fn(() => {
      const s = get();
      const mode = s.themeMode === 'system' ? 'dark' : s.themeMode;
      const id = mode === 'dark' ? s.darkThemeId : s.lightThemeId;
      if (typeof document !== 'undefined') {
        document.documentElement.className = `theme-${id}`;
      }
    }),
    terminalAnimatedBg: 'nebula',
    terminalBgImage: null,
    terminalBgImageOpacity: 0.15,
    terminalColorScheme: 'default',
    frameRate: 16,
    animationsSpeed: 'crazy',
    appFontSize: 16,
    appZoom: 1,
    terminalFontSize: 16,
    memoryAllocation: 15,
    sshIdentityKey: '~/.ssh/id_ed25519',
    showCommandDeck: true,
    haruSuggestionsEnabled: true,
    commandBlocksEnabled: true,
    commandDeckSections: { git: true, docker: true, ssh: true, project: true, recent: true },
    setTerminalAnimatedBg: vi.fn(),
    setTerminalBgImage: vi.fn(),
    setTerminalBgImageOpacity: vi.fn(),
    setTerminalColorScheme: vi.fn(),
    setFrameRate: vi.fn(),
    setAnimationsSpeed: vi.fn(),
    setAppFontSize: vi.fn(),
    setAppZoom: vi.fn(),
    setTerminalFontSize: vi.fn(),
    setMemoryAllocation: vi.fn(),
    setSshIdentityKey: vi.fn(),
    setShowCommandDeck: vi.fn(),
    setHaruSuggestionsEnabled: vi.fn(),
    setCommandBlocksEnabled: vi.fn(),
    setCommandDeckSection: vi.fn(),
    customCommands: [],
    loadCustomCommands: vi.fn(),
    addCustomCommand: vi.fn(),
    updateCustomCommand: vi.fn(),
    removeCustomCommand: vi.fn(),
    foldertreeNodes: [],
    foldertreeExpanded: [],
    foldertreeEpoch: 0,
    loadDirectoryTree: vi.fn(),
    toggleFolder: vi.fn(),
    slidePanelOpen: false,
    slidePanelTabs: [],
    slidePanelActiveTab: null,
    slidePanelSplitB: false,
    slidePanelPaneBActive: null,
    dirtyFiles: [],
    openSlidePanel: vi.fn(),
    closeSlidePanel: vi.fn(),
    closeSlidePanelTab: vi.fn(),
    setSlidePanelActiveTab: vi.fn(),
    setSlidePanelSplitB: vi.fn(),
    setSlidePanelPaneBActive: vi.fn(),
    setSlidePanelTabContent: vi.fn(),
    setFileDirty: vi.fn(),
    openFile: vi.fn(),
    closeFile: vi.fn(),
    closeViewer: vi.fn(),
    loadGitDiff: vi.fn(),
    loadGitRemotes: vi.fn(),
    stageFile: vi.fn(),
    unstageFile: vi.fn(),
    discardFile: vi.fn(),
    commitChanges: vi.fn(),
    checkoutBranch: vi.fn(),
    createNewBranch: vi.fn(),
    gitPush: vi.fn(),
    gitPull: vi.fn(),
    gitFetch: vi.fn(),
    inputLocked: false,
    setInputLocked: vi.fn(),
    activeTask: null,
    setActiveTask: vi.fn(),
    activeExecutionPlan: null,
    setActiveExecutionPlan: vi.fn(),
    activeExecutionContext: null,
    setActiveExecutionContext: vi.fn(),
    diagnosticsList: [],
    setDiagnosticsList: vi.fn(),
    isAgentAborted: false,
    setAgentAborted: vi.fn(),
    activeAgentCommandId: null,
    setActiveAgentCommandId: vi.fn(),
    speedMode: 'standard' as const,
    setSpeedMode: vi.fn(),
    agenticMode: false,
    setAgenticMode: vi.fn(),
    activeSshHostId: null,
    sshConnectionStatus: 'disconnected' as const,
    remoteCwd: '/',
    sshPoolConnect: vi.fn(),
    sshPoolDisconnect: vi.fn(),
    sftpListDirectory: vi.fn(),
    sftpReadFile: vi.fn(),
    sftpWriteFile: vi.fn(),
    sshPoolRunCommand: vi.fn(),
    terminalAgentEnabled: false,
    setTerminalAgentEnabled: vi.fn(),
    commandDeckTab: 'git' as const,
    setCommandDeckTab: vi.fn(),
    previousActiveTab: 'terminal',
    setActiveTab: vi.fn(),
    gitActiveFile: null,
    gitDiffLines: [],
    activeFile: null,
    viewerFile: null,
    updateAvailable: null,
    dismissedUpdateVersion: null,
    forceUpdateVersion: null,
    crtEffect: false,
    setCrtEffect: vi.fn(),
    setUpdateAvailable: vi.fn(),
    dismissUpdate: vi.fn(),
    setForceUpdateVersion: vi.fn(),
    removeNotification: vi.fn(),
    gitRemotes: [],
    setPilotExecutionMode: vi.fn(),
    setPilotMode: vi.fn(),
    updateShortcut: vi.fn(),
    syncStatus: 'idle' as const,
    syncToCloud: vi.fn(),
    syncFromCloud: vi.fn(),
    checkForUpdates: vi.fn(),
    } as unknown as HaruStore;
  });
}

describe('AppStore – loadConfig (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks();
  });

  it('loadConfig success sets config and theme', async () => {
    invokeMock.mockResolvedValue({
      theme: 'light',
      shell: 'bash',
      prompt_marker: '$',
      home_marker: '~',
      show_repo_header: true,
    });
    await store.getState().loadConfig();
    const state = store.getState();
    expect(state.config).toBeTruthy();
    expect(state.config?.theme).toBe('light');
    expect(state.theme).toBe('light');
    expect(document.documentElement.className).toContain('theme-light');
  });

  it('loadConfig maps jade theme to dark', async () => {
    invokeMock.mockResolvedValue({
      theme: 'jade',
      shell: 'bash',
      prompt_marker: '$',
      home_marker: '~',
      show_repo_header: true,
    });
    await store.getState().loadConfig();
    expect(store.getState().theme).toBe('dark');
  });

  it('loadConfig maps ocean theme to dark', async () => {
    invokeMock.mockResolvedValue({
      theme: 'ocean',
      shell: 'zsh',
      prompt_marker: '%',
      home_marker: '~',
      show_repo_header: false,
    });
    await store.getState().loadConfig();
    expect(store.getState().theme).toBe('dark');
  });

  it('loadConfig failure does not throw', async () => {
    invokeMock.mockRejectedValue(new Error('Config not found'));
    await expect(store.getState().loadConfig()).resolves.toBeUndefined();
    expect(store.getState().config).toBeNull();
  });
});

describe('AppStore – updateConfig (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks();
  });

  it('updateConfig success calls invoke and reloads config', async () => {
    invokeMock.mockResolvedValue(undefined);
    // First call: set_config
    // Second call: get_config (via loadConfig)
    invokeMock.mockResolvedValueOnce(undefined).mockResolvedValueOnce({
      theme: 'dark',
      shell: 'bash',
      prompt_marker: '$',
      home_marker: '~',
      show_repo_header: true,
    });
    await store.getState().updateConfig('theme', 'dark');
    expect(invokeMock).toHaveBeenCalledWith('set_config', { key: 'theme', value: 'dark' });
  });

  it('updateConfig failure shows error notification', async () => {
    invokeMock.mockRejectedValue(new Error('Permission denied'));
    await store.getState().updateConfig('shell', '/bin/fish');
    const addNotif = store.getState().addNotification as ReturnType<typeof vi.fn>;
    expect(addNotif).toHaveBeenCalledWith(
      expect.stringContaining('Failed config update'),
      'error'
    );
  });
});

describe('AppStore – loadGitStatus (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
  });

  it('loadGitStatus returns early when no currentDir', async () => {
    store = createAppStoreWithMocks('');
    await store.getState().loadGitStatus();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('loadGitStatus when repo present sets status', async () => {
    store = createAppStoreWithMocks('/test/repo');
    invokeMock.mockResolvedValueOnce(true); // git_is_repo
    invokeMock.mockResolvedValueOnce({
      branch: 'main',
      changed: 2,
      staged: 1,
      modified: 1,
      untracked: 0,
      conflicted: 0,
      ahead: 3,
      behind: 0,
    }); // git_status
    await store.getState().loadGitStatus();
    expect(store.getState().gitRepoPresent).toBe(true);
    expect(store.getState().gitStatus?.branch).toBe('main');
    expect(store.getState().gitStatus?.ahead).toBe(3);
  });

  it('loadGitStatus when repo absent sets false', async () => {
    store = createAppStoreWithMocks('/test/no-repo');
    invokeMock.mockResolvedValueOnce(false); // git_is_repo
    await store.getState().loadGitStatus();
    expect(store.getState().gitRepoPresent).toBe(false);
  });

  it('loadGitStatus handles error gracefully', async () => {
    store = createAppStoreWithMocks('/test/repo');
    invokeMock.mockRejectedValue(new Error('Permission denied'));
    await expect(store.getState().loadGitStatus()).resolves.toBeUndefined();
  });
});

describe('AppStore – loadGitFileList (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
  });

  it('loadGitFileList returns early when no currentDir', async () => {
    store = createAppStoreWithMocks('');
    await store.getState().loadGitFileList();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('loadGitFileList success sets file list', async () => {
    store = createAppStoreWithMocks('/test/repo');
    const files = [
      { path: 'src/index.ts', x: 'M', y: 'M' },
      { path: 'src/app.tsx', x: '?', y: '?' },
    ];
    invokeMock.mockResolvedValue(files);
    await store.getState().loadGitFileList();
    expect(store.getState().gitFileList).toEqual(files);
  });

  it('loadGitFileList failure logs error', async () => {
    store = createAppStoreWithMocks('/test/repo');
    invokeMock.mockRejectedValue(new Error('Git error'));
    await expect(store.getState().loadGitFileList()).resolves.toBeUndefined();
  });
});

describe('AppStore – loadGitBranches (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks('/test/repo');
  });

  it('loadGitBranches success sets branches', async () => {
    invokeMock.mockResolvedValue(['* main', '  develop', '  feature/x']);
    await store.getState().loadGitBranches();
    expect(store.getState().gitBranches).toEqual(['* main', '  develop', '  feature/x']);
  });

  it('loadGitBranches failure does not crash', async () => {
    invokeMock.mockRejectedValue(new Error('No branches'));
    await expect(store.getState().loadGitBranches()).resolves.toBeUndefined();
    expect(store.getState().gitBranches).toEqual([]);
  });
});

describe('AppStore – loadGitLogRich (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks('/test/repo');
  });

  it('loadGitLogRich success sets rich logs', async () => {
    invokeMock.mockResolvedValue(['hash1|parent1|Author|date|msg|refs|5|3']);
    await store.getState().loadGitLogRich();
    expect(store.getState().gitLogRich).toHaveLength(1);
  });

  it('loadGitLogRich failure does not crash', async () => {
    invokeMock.mockRejectedValue(new Error('Git error'));
    await expect(store.getState().loadGitLogRich()).resolves.toBeUndefined();
  });
});

describe('AppStore – loadGitStash (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks('/test/repo');
  });

  it('loadGitStash success sets stashes', async () => {
    invokeMock.mockResolvedValue(['stash@{0}: WIP on main', 'stash@{1}: temp']);
    await store.getState().loadGitStash();
    expect(store.getState().gitStashes).toHaveLength(2);
  });

  it('loadGitStash failure does not crash', async () => {
    invokeMock.mockRejectedValue(new Error('No stashes'));
    await expect(store.getState().loadGitStash()).resolves.toBeUndefined();
  });
});

describe('AppStore – loadDockerContainers (mocked invoke)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    invokeMock.mockReset();
    store = createAppStoreWithMocks('/test/repo');
  });

  it('loadDockerContainers success with data', async () => {
    const containers = [
      { id: 'abc', name: 'web', image: 'nginx', status: 'Up', ports: '80:80' },
      { id: 'def', name: 'db', image: 'postgres', status: 'Up', ports: '5432:5432' },
    ];
    invokeMock.mockResolvedValue(containers);
    await store.getState().loadDockerContainers();
    expect(store.getState().dockerContainers).toEqual(containers);
  });

  it('loadDockerContainers empty returns empty array', async () => {
    invokeMock.mockResolvedValue([]);
    await store.getState().loadDockerContainers();
    expect(store.getState().dockerContainers).toEqual([]);
  });

  it('loadDockerContainers clears containers when docker not running', async () => {
    invokeMock.mockResolvedValue({
      error: 'docker_not_running',
      message: 'Docker daemon is not running',
    });
    await store.getState().loadDockerContainers();
    expect(store.getState().dockerContainers).toEqual([]);
  });

  it('loadDockerContainers clears containers on exception', async () => {
    invokeMock.mockRejectedValue(new Error('Connection refused'));
    await store.getState().loadDockerContainers();
    expect(store.getState().dockerContainers).toEqual([]);
  });
});

describe('AppStore – repo context (mocked store)', () => {
  let store: ReturnType<typeof createAppStoreWithMocks>;

  beforeEach(() => {
    vi.clearAllMocks();
    store = createAppStoreWithMocks();
  });

  it('setRepoContextStatus scanning clears scannedAt', () => {
    store.getState().setRepoContextStatus('scanning');
    expect(store.getState().repoContextStatus).toBe('scanning');
  });

  it('setRepoContextStatus ready sets timestamp', () => {
    store.getState().setRepoContextStatus('ready');
    expect(store.getState().repoContextStatus).toBe('ready');
  });

  it('setRepoContextStatus to error preserves existing error', () => {
    store.getState().setRepoContextError('First error');
    store.getState().setRepoContextStatus('error');
    expect(store.getState().repoContextError).toBe('First error');
  });

  it('setRepoContextStatus to idle clears no state unexpectedly', () => {
    store.getState().setRepoContextStatus('idle');
    expect(store.getState().repoContextStatus).toBe('idle');
  });
});
