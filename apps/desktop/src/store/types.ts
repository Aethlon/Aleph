import type { CustomTheme } from '../lib/theme/themes';
import type { ExecutionPlan } from '../lib/agent/plan-store';

export interface SystemMetrics {
    cpu: number;
    memory: number;
    totalMemory: number;
}

export interface GitStatus {
    head?: string;
    branch?: string;
    changed: number;
    staged: number;
    modified: number;
    untracked: number;
    conflicted: number;
    ahead: number;
    behind: number;
}

export interface GitFileEntry {
    path: string;
    x: string;
    y: string;
}

/** One row of `git remote -v`, as the backend's `git_remotes` command returns it. */
export interface GitRemote {
    name: string;
    url: string;
}

export interface FileNode {
    name: string;
    absolute_path: string;
    is_dir: boolean;
    children?: FileNode[];
}

export interface DockerContainer {
    id: string;
    name: string;
    image: string;
    status: string;
    ports: string;
}

/** `docker_container_stats` returns `serde_json::Value`; this is the shape the
 *  Docker cockpit renders. `getContainerStats` resolves to `null` on failure. */
export interface DockerContainerStats {
    cpu: string;
    memory: string;
    netIO: string;
    blockIO: string;
    pids: string;
}

/** One row of the Problems list. Flat rather than LSP-shaped: these are already
 *  resolved to a file/line by the backend before they reach the store. */
export interface TerminalDiagnostic {
    filePath: string;
    line: number;
    column: number;
    message: string;
    severity: string;
}

export interface ContextUsage {
    promptTokens: number;
    completionTokens: number;
    totalTokens: number;
    cachedTokens: number;
    reasoningTokens: number;
    cost: number;
    model: string;
    provider: string;
    timestamp: number;
}

export interface AppConfig {
    startup_dir?: string;
    shell?: string;
    prompt_marker: string;
    home_marker: string;
    show_repo_header: boolean;
    theme: string;
    theme_mode?: string;
    dark_theme?: string;
    light_theme?: string;
    custom_dark_theme?: string;
    custom_light_theme?: string;
    ai_provider?: string;
    openai_api_key?: string;
    anthropic_api_key?: string;
    deepseek_api_key?: string;
    gemini_api_key?: string;
    custom_model?: string;
    custom_base_url?: string;
    enabled_auth_providers?: string[];
    agent_readonly?: boolean;
    agent_reply_first?: boolean;
    agent_streaming?: boolean;
}

export interface KeyboardShortcuts {
    copy: string;
    paste: string;
    newTab: string;
    closeTab: string;
    clearTerm: string;
    commandDeck: string;
    selectAll: string;
    nextTab: string;
    prevTab: string;
    reload: string;
    listShells: string;
    toggleGit: string;
    toggleFileTree: string;
    toggleRightPanel: string;
    toggleLeftSidebar: string;
    toggleTerminal: string;
    newSessionTab: string;
    themePicker: string;
    quickOpen: string;
    commandPalette: string;
    search: string;
    problems: string;
    settings: string;
}

export interface TerminalTab {
    id: string;
    title: string;
    cwd: string;
    shell?: string;
    created_at: number;
    last_active: number;
}

/** Tabs in the bottom dock (the `terminal-panel` ResizablePanel slot in AppShell). */
export type BottomDockTabId = 'terminal' | 'tasks' | 'search' | 'problems' | 'output' | 'ports' | 'debug';

export interface TerminalSettings {
    font_size: number;
    font_family: string;
    cursor_style: 'block' | 'bar' | 'underline';
    scrollback_lines: number;
    shell: string | null;
    /** Copy to clipboard automatically when text is selected in a terminal. */
    copy_on_select: boolean;
}

/** A secondary split column in the bottom-dock terminal (the primary pane is
 *  the existing active-tab machinery inside TerminalPanel). */
export interface TerminalSplitColumn {
    id: string;
    shell?: string;
}

export interface TerminalSearchState {
    query: string;
    results: number[];
    currentMatch: number;
    visible: boolean;
}

export interface CustomCommand {
    id: string;
    alias: string;       // e.g. "wefsh" — what user types or triggers from menu
    command: string;     // e.g. "docker compose up -d"
    label: string;       // human label shown in suggestions / command deck
    category: string;    // e.g. "docker" | "git" | "project" | "custom"
    shortcut?: string;   // e.g. "ctrl+shift+n" — optional global keyboard shortcut
}

/** One editor pane in the slide panel: an ordered list of tab ids (file paths
 *  or `view:*` ids) plus which of them is active. Tab metadata itself lives in
 *  `slidePanelTabs`; every tab id must live in EXACTLY one pane and there are
 *  always between 1 and 4 panes. */
export interface SlidePaneState {
    id: string;
    tabs: string[];
    active: string | null;
}

/** The plan staged for approval. `isApproved` is not written by the plan-review
 *  flow, but ChatPanel gates the modal on it, so the field has to be readable. */
export type ActiveExecutionPlan = ExecutionPlan & { isApproved?: boolean };

export interface TerminalSlice {
    activeTab: string;
    previousActiveTab: string;
    setActiveTab: (tab: string) => void;
    currentDir: string;
    setCurrentDir: (dir: string) => void;
    gitActiveFile: string | null;
    gitDiffLines: string[];
    activeFile: { path: string; name: string; content: string } | null;
    viewerFile: { path: string; name: string } | null;
    slidePanelOpen: boolean;
    slidePanelTabs: Array<{ path: string; name: string; kind: 'directory' | 'text' | 'image' | 'pdf' | 'binary' | 'too_large' | 'view'; content?: string }>;
    /** Active tab of the FOCUSED pane (kept in sync for legacy consumers). */
    slidePanelActiveTab: string | null;
    /** Multi-pane editor layout (see SlidePaneState). */
    slidePanes: SlidePaneState[];
    /** Pane that receives focus-driven actions (Ctrl+W / Ctrl+Tab / splits). */
    focusedPaneId: string;
    openSlidePanel: (path: string) => Promise<void>;
    openViewTab: (id: string, name: string) => void;
    closeSlidePanel: () => void;
    closeSlidePanelTab: (path: string) => void;
    setSlidePanelActiveTab: (path: string) => void;
    /** Replace the whole pane layout (normalized against slidePanelTabs). */
    setSlidePanes: (panes: SlidePaneState[]) => void;
    /** Activate a tab within a specific pane. */
    setActiveInPane: (paneId: string, path: string) => void;
    /** Move (or reorder, when toPaneId is the owning pane) a tab; enforces single membership. */
    moveTabBetweenPanes: (path: string, toPaneId: string, index?: number) => void;
    /** Focus a pane; global active tab follows the focused pane. */
    setFocusedPane: (paneId: string) => void;
    setSlidePanelTabContent: (path: string, content: string) => void;
    dirtyFiles: string[];
    setFileDirty: (path: string, dirty: boolean) => void;
    openFile: (path: string) => Promise<void>;
    closeFile: () => void;
    closeViewer: () => void;
    foldertreeNodes: FileNode[];
    foldertreeExpanded: string[];
    foldertreeEpoch: number;
    loadDirectoryTree: () => Promise<void>;
    toggleFolder: (path: string) => Promise<void>;
    stageFile: (path: string) => Promise<void>;
    unstageFile: (path: string) => Promise<void>;
    discardFile: (path: string) => Promise<void>;
    commitChanges: (message: string) => Promise<void>;
    checkoutBranch: (branch: string) => Promise<void>;
    createNewBranch: (branch: string) => Promise<void>;
    gitPush: (remote?: string, branch?: string) => Promise<void>;
    gitPull: (remote?: string, branch?: string) => Promise<void>;
    gitFetch: (remote?: string) => Promise<void>;
    gitRemotes: GitRemote[];
    loadGitRemotes: () => Promise<void>;
    /**
     * Coalesced git data refresh: trailing-debounced, deduped against any
     * in-flight run, and hash-gated (skips downstream loads when HEAD+status
     * are unchanged since the last good refresh).
     */
    refreshGit: (dir?: string) => void;
    /** Same pipeline as refreshGit but bypasses the hash gate (post-mutation). */
    forceRefreshGit: (dir?: string) => void;
    inputLocked: boolean;
    setInputLocked: (flag: boolean) => void;
    rightPanelOpen: boolean;
    setRightPanelOpen: (open: boolean) => void;
    leftSidebarCollapsed: boolean;
    setLeftSidebarCollapsed: (collapsed: boolean) => void;
    terminalVisible: boolean;
    setTerminalVisible: (visible: boolean) => void;
    /** Terminal dock promoted to the full height of the workbench. */
    terminalFullscreen: boolean;
    setTerminalFullscreen: (fullscreen: boolean) => void;
    /** Which tab is active in the bottom dock (terminal-panel slot in AppShell). */
    bottomDockTab: BottomDockTabId;
    setBottomDockTab: (tab: BottomDockTabId) => void;
    terminalTabs: TerminalTab[];
    activeTerminalTabId: string | null;
    activeTerminalPtyId: string | null;
    createTerminalTab: (cwd?: string, title?: string, shell?: string) => Promise<void>;
    closeTerminalTab: (id: string) => Promise<void>;
    setActiveTerminalTab: (id: string) => void;
    renameTerminalTab: (id: string, title: string) => Promise<void>;
    restoreTerminalTabs: (projectPath: string) => Promise<void>;
    clearAllTerminalTabs: () => void;
    terminalSettings: TerminalSettings;
    setTerminalSettings: (settings: Partial<TerminalSettings>) => void;
    terminalSearch: TerminalSearchState;
    setTerminalSearch: (search: Partial<TerminalSearchState>) => void;
    terminalSessionIds: string[];
    setTerminalSessionIds: (ids: string[]) => void;
    showCommandDeck: boolean;
    setShowCommandDeck: (flag: boolean) => void;
    commandDeckSections: {
        git: boolean;
        docker: boolean;
        ssh: boolean;
        project: boolean;
        recent: boolean;
    };
    setCommandDeckSection: (section: keyof TerminalSlice['commandDeckSections'], enabled: boolean) => void;
    commandDeckTab: 'git' | 'docker' | 'ssh';
    setCommandDeckTab: (tab: 'git' | 'docker' | 'ssh') => void;
    haruSuggestionsEnabled: boolean;
    setHaruSuggestionsEnabled: (flag: boolean) => void;
    commandBlocksEnabled: boolean;
    setCommandBlocksEnabled: (flag: boolean) => void;
    terminalAgentEnabled: boolean;
    setTerminalAgentEnabled: (flag: boolean) => void;
    customCommands: CustomCommand[];
    loadCustomCommands: () => Promise<void>;
    addCustomCommand: (cmd: CustomCommand) => Promise<void>;
    updateCustomCommand: (id: string, cmd: Partial<CustomCommand>) => Promise<void>;
    removeCustomCommand: (id: string) => Promise<void>;
    activeTask: {
        id: number;
        command: string;
        status: 'running' | 'success' | 'failed';
        source?: 'agent' | 'terminal';
        risk?: 'safe' | 'confirm' | 'blocked';
        sandbox?: boolean;
        startedAt?: number;
    } | null;
    setActiveTask: (task: TerminalSlice['activeTask']) => void;
    activeExecutionPlan: ActiveExecutionPlan | null;
    setActiveExecutionPlan: (plan: ActiveExecutionPlan | null) => void;
    activeExecutionContext: Record<string, unknown> | null;
    setActiveExecutionContext: (context: Record<string, unknown> | null) => void;
    diagnosticsList: TerminalDiagnostic[];
    setDiagnosticsList: (diagnostics: TerminalDiagnostic[]) => void;
    isAgentAborted: boolean;
    setAgentAborted: (flag: boolean) => void;
    activeAgentCommandId: number | null;
    setActiveAgentCommandId: (id: number | null) => void;
    speedMode: 'standard' | 'fast';
    setSpeedMode: (mode: 'standard' | 'fast') => void;
    activeSshHostId: string | null;
    sshConnectionStatus: 'disconnected' | 'connecting' | 'connected';
    remoteCwd: string;
    sshPoolConnect: (hostId: string, host: string, port: number, user: string, keyPath?: string, password?: string, useKey?: boolean) => Promise<void>;
    sshPoolDisconnect: (hostId: string) => Promise<void>;
    sftpListDirectory: (path: string) => Promise<unknown[]>;
    sftpReadFile: (path: string) => Promise<string>;
    sftpWriteFile: (path: string, content: string) => Promise<void>;
    sshPoolRunCommand: (command: string) => Promise<{ stdout: string; stderr: string; exit_code: number }>;
    /** Secondary terminal split columns (columns right of the primary pane). */
    terminalSplitPanes: TerminalSplitColumn[];
    addTerminalSplitColumn: (shell?: string) => void;
    closeTerminalSplitPane: (id: string) => void;
    closeAllTerminalSplitPanes: () => void;
    /** Preferred total column count (persisted so splits survive restarts). */
    terminalSplitPref: number;
    setTerminalSplitPref: (count: number) => void;
    /** Last shell profile used per project path (non-persisted). */
    lastShellsByProject: Record<string, string>;
    setLastShellForProject: (projectPath: string, shell: string) => void;
}

export interface UpdateBannerInfo {
    version: string;
    notes: string;
    date: string | null;
    forceUpdate: boolean;
}

export interface UiSlice {
    theme: string;
    themeMode: 'light' | 'dark' | 'system';
    darkThemeId: string;
    lightThemeId: string;
    customDarkTheme: CustomTheme | null;
    customLightTheme: CustomTheme | null;
    setThemeMode: (mode: 'light' | 'dark' | 'system') => void;
    setDarkTheme: (id: string) => void;
    setLightTheme: (id: string) => void;
    setCustomTheme: (mode: 'dark' | 'light', tokens: CustomTheme) => void;
    clearCustomTheme: (mode: 'dark' | 'light') => void;
    applyEffectiveTheme: () => void;
    notifications: Array<{ id: string; message: string; type: 'info' | 'error' | 'success'; expiresAt?: number }>;
    updateAvailable: UpdateBannerInfo | null;
    dismissedUpdateVersion: string | null;
    setUpdateAvailable: (info: UpdateBannerInfo | null) => void;
    dismissUpdate: () => void;
    forceUpdateVersion: string | null;
    setForceUpdateVersion: (version: string | null) => void;
    terminalAnimatedBg: 'none' | 'cyber-grid' | 'nebula' | 'silk' | 'matrix' | 'aurora' | 'space-dust';
    terminalBgImage: string | null;
    terminalBgImageOpacity: number;
    terminalColorScheme: 'default' | 'green-teal' | 'purple-haze' | 'monokai' | 'solarized';
    crtEffect: boolean;
    frameRate: number;
    animationsSpeed: 'crazy' | 'smooth' | 'none';
    terminalFontSize: number;
    appFontSize: number;
    appFontFamily: string;
    appZoom: number;
    setTerminalAnimatedBg: (bg: 'none' | 'cyber-grid' | 'nebula' | 'silk' | 'matrix' | 'aurora' | 'space-dust') => void;
    setTerminalBgImage: (img: string | null) => void;
    setTerminalBgImageOpacity: (opacity: number) => void;
    setTerminalColorScheme: (scheme: 'default' | 'green-teal' | 'purple-haze' | 'monokai' | 'solarized') => void;
    setCrtEffect: (flag: boolean) => void;
    setFrameRate: (rate: number) => void;
    setAnimationsSpeed: (speed: 'crazy' | 'smooth' | 'none') => void;
    setTerminalFontSize: (size: number) => void;
    setAppFontSize: (size: number) => void;
    setAppFontFamily: (font: string) => void;
    setAppZoom: (zoom: number) => void;
    setTheme: (t: string) => void;
    addNotification: (message: string, type: 'info' | 'error' | 'success') => void;
    removeNotification: (id: string) => void;
}

export interface AppSlice {
    dockerContainers: DockerContainer[];
    gitStatus: GitStatus | null;
    gitRepoPresent: boolean;
    gitFileList: GitFileEntry[];
    gitBranches: string[];
    gitLogRich: string[];
    gitStashes: string[];
    config: AppConfig | null;
    sshIdentityKey: string;
    setSshIdentityKey: (key: string) => void;
    memoryAllocation: number;
    setMemoryAllocation: (pct: number) => void;
    loadConfig: () => Promise<void>;
    updateConfig: (key: string, value: unknown) => Promise<void>;
    loadGitStatus: () => Promise<void>;
    loadGitFileList: () => Promise<void>;
    loadGitDiff: (path: string) => Promise<void>;
    loadGitBranches: () => Promise<void>;
    loadGitLogRich: () => Promise<void>;
    loadGitStash: () => Promise<void>;
    loadDockerContainers: () => Promise<void>;
    getContainerStats: (id: string) => Promise<DockerContainerStats | null>;
    getContainerLogs: (id: string, tail?: number) => Promise<string[]>;
    profile: {
        displayName: string;
        avatarColor: string;
        hasOnboarded: boolean;
        plan: string;
        email?: string;
        aiQuotaUsed: number;
        aiQuotaLimit: number;
        aiQuotaResetAt?: string;
        aiEditApiKey?: string;
        aiEditApiProvider?: string;
        aiModel?: string;
        aiThinkingMode?: string;
        aiThinkingLevel?: string;
    };
    setProfile: (p: Partial<AppSlice['profile']>) => void;
    pilotChatHistory: Array<{
        id: number;
        role: 'user' | 'assistant';
        content: string;
        command?: string;
        status?: string;
        timestamp: number;
        output?: string;
        exit_code?: number;
        activities?: string;
        parts?: import('../lib/agent/stream/types').MessagePart[];
        /** Backend harness session this message belongs to (History tab links). */
        sessionId?: string;
        /** Goal/prompt of the task this message belongs to. */
        goal?: string;
    }>;
    pilotChatBusy: boolean;
    loadChatHistory: () => Promise<void>;
    addPilotChatMessage: (role: 'user' | 'assistant', content: string, command?: string, status?: string, activities?: string) => Promise<number>;
    updatePilotChatMessage: (id: number, status: string, output?: string, exitCode?: number, editedCommand?: string, activities?: string, content?: string) => Promise<void>;
    setMessageParts: (id: number, parts: import('../lib/agent/stream/types').MessagePart[]) => void;
    clearChatHistory: () => Promise<void>;
    pilotExecutionMode: 'autopilot' | 'partial' | 'manual';
    setPilotExecutionMode: (mode: 'autopilot' | 'partial' | 'manual') => void;
    pilotMode: 'agent' | 'chat' | 'plan';
    setPilotMode: (mode: 'agent' | 'chat' | 'plan') => void;
    /** Active Rust-harness session id while an agent run is in progress. */
    harnessSessionId: string | null;
    setHarnessSessionId: (id: string | null) => void;
    buildPhase: 'idle' | 'understanding' | 'researching' | 'planning' | 'executing' | 'verifying';
    setBuildPhase: (phase: 'idle' | 'understanding' | 'researching' | 'planning' | 'executing' | 'verifying') => void;
    agentReadOnly: boolean;
    setAgentReadOnly: (flag: boolean) => void;
    agentReplyFirst: boolean;
    setAgentReplyFirst: (flag: boolean) => void;
    agentStreaming: boolean;
    setAgentStreaming: (flag: boolean) => void;
    shortcuts: KeyboardShortcuts;
    updateShortcut: (key: keyof KeyboardShortcuts, value: string) => void;
    checkForUpdates: () => Promise<void>;
    repoContextStatus: 'idle' | 'scanning' | 'ready' | 'error';
    repoContextError: string | null;
    setRepoContextStatus: (status: 'idle' | 'scanning' | 'ready' | 'error') => void;
    setRepoContextError: (error: string | null) => void;
    contextUsage: ContextUsage | null;
    setContextUsage: (usage: ContextUsage) => void;
    sessionTotalCost: number;
    sessionTotalTokens: number;
    autoProvider: boolean;
    setAutoProvider: (flag: boolean) => void;
    taskList: { id: string; description: string; file?: string; done: boolean }[];
    addTask: (description: string, file?: string) => void;
    toggleTask: (id: string) => void;
    clearTasks: () => void;
    updateTaskList: (tasks: { id: string; description: string; file?: string; done: boolean }[]) => void;
    pendingQuestion: {
        question: string;
        options: string[];
        suggestions: string[];
        resolve: (answer: string) => void;
    } | null;
    setPendingQuestion: (q: { question: string; options: string[]; suggestions: string[]; resolve: (answer: string) => void } | null) => void;
    requirementsBrief: string;
    setRequirementsBrief: (brief: string) => void;
}

export interface SyncPayload {
  customCommands: CustomCommand[];
  theme: string;
  shortcuts: KeyboardShortcuts;
  terminalAnimatedBg: string;
  terminalBgImage: string | null;
  terminalBgImageOpacity: number;
  terminalColorScheme: string;
  frameRate: number;
  animationsSpeed: string;
  appFontSize: number;
  appZoom: number;
  terminalFontSize: number;
  memoryAllocation: number;
  sshIdentityKey: string;
  showCommandDeck: boolean;
  haruSuggestionsEnabled: boolean;
  commandBlocksEnabled: boolean;
  commandDeckSections: {
    git: boolean; docker: boolean; ssh: boolean; project: boolean; recent: boolean;
  };
  agentReadOnly: boolean;
  agentReplyFirst: boolean;
  agentStreaming: boolean;
  autoProvider: boolean;
  syncedAt: number;
}

export type SyncStatus = 'idle' | 'syncing' | 'success' | 'error';

export interface HaruStore extends TerminalSlice, UiSlice, AppSlice {}
