/**
 * Clear sensitive workspace UI state when the Aleph account is invalid,
 * expired, offline, or signed out.
 *
 * The gate unmounts the workspace immediately; this also wipes the stores and
 * non-theme caches so a later account on the same webview cannot see the
 * previous account's files, prompts, sessions, drafts or credentials.
 * Appearance/theme preferences are deliberately preserved.
 */

const SENSITIVE_STORAGE_KEYS = [
  'haru:profile',
  'haru:cloud-token',
  'haru:cloud-control-url',
  'haru-agent-sessions-v1',
  'haru:pending-open-project',
  'haru-xw:pending-bot-thread',
  'haru:agent-browser-url',
  'haru-thread-selection',
  'haru-bookmarks',
];

const SENSITIVE_STORAGE_PREFIXES = ['haru:artifacts:'];

function clearSensitiveStorageSync(): void {
  try {
    if (typeof localStorage === 'undefined') return;
    for (const key of SENSITIVE_STORAGE_KEYS) localStorage.removeItem(key);
    for (const prefix of SENSITIVE_STORAGE_PREFIXES) {
      const doomed: string[] = [];
      for (let i = 0; i < localStorage.length; i += 1) {
        const key = localStorage.key(i);
        if (key && key.startsWith(prefix)) doomed.push(key);
      }
      for (const key of doomed) localStorage.removeItem(key);
    }
  } catch {
    /* storage unavailable */
  }
}

async function clearStoreModules(): Promise<void> {
  await Promise.allSettled([
    (async () => {
      const { useHaruStore } = await import('../store/haruStore');
      useHaruStore.setState({
        projects: [],
        currentProject: null,
        selectedProject: null,
        indexingStatus: 'idle',
        indexerDetail: null,
        indexPhase: 'Idle',
        indexError: null,
        lastIndexSummary: null,
        indexProjectPath: null,
        indexVersion: 0,
        searchResults: [],
      });
    })(),
    (async () => {
      const store = await import('../store');
      store.useStore.setState((state) => ({
        currentDir: '',
        gitActiveFile: null,
        gitDiffLines: [],
        activeFile: null,
        viewerFile: null,
        slidePanelOpen: false,
        slidePanelTabs: [],
        slidePanelActiveTab: null,
        slidePanes: [{ id: 'main', tabs: [], active: null }],
        focusedPaneId: 'main',
        dirtyFiles: [],
        foldertreeNodes: [],
        foldertreeExpanded: [],
        gitStatus: null,
        gitFileList: [],
        gitBranches: [],
        gitLogRich: [],
        gitStashes: [],
        dockerContainers: [],
        terminalTabs: [],
        activeTerminalTabId: null,
        activeTerminalPtyId: null,
        terminalVisible: false,
        notifications: [],
        pilotChatHistory: [],
        pilotChatBusy: false,
        taskList: [],
        harnessSessionId: null,
        config: null,
        profile: {
          ...state.profile,
          displayName: '',
          email: '',
          aiEditApiKey: '',
        },
      }));
      store.useEditorTabStore.setState({ editorTabs: {} });
    })(),
    (async () => {
      const { useAgentPrefs } = await import('../agent-window/prefs');
      useAgentPrefs.setState({
        lastProjectPath: null,
        lastThreadId: null,
        workspacePanelOpen: false,
        workspacePanelTabs: [],
        workspacePanelRecentClosed: [],
        drafts: {},
        reviewComments: {},
        splitActive: false,
        splitSecondaryConversationId: null,
      });
    })(),
    (async () => {
      const { useAgentWindowStore } = await import('../agent-window/agentStore');
      useAgentWindowStore.setState({
        view: 'dashboard',
        selectedProjectId: null,
        openConversationId: null,
        openRoomId: null,
        crewBotId: null,
        split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
        navStack: [{ view: 'dashboard', conversationId: null }],
        navIndex: 0,
        sessions: [],
        sessionsLoading: true,
        pending: [],
        closedThreadIds: [],
        dockOpen: false,
        settingsOpen: false,
        workspacePanelOpen: false,
        workspacePanelTabs: [],
        workspacePanelActive: 'review',
        workspacePanelRecentClosed: [],
        browserRequest: null,
        historyOpen: false,
        composeOpen: false,
        composerSeed: null,
        syncNote: null,
        syncNoteTs: 0,
      });
    })(),
    (async () => {
      const { useAgentRunStore } = await import('../store/agentRunStore');
      useAgentRunStore.setState({ runs: [], dags: [], approvals: [], ready: false });
    })(),
    (async () => {
      const { useWorldStore } = await import('../store/worldStore');
      useWorldStore.getState().dispose();
      useWorldStore.getState().clear();
    })(),
    (async () => {
      const { useVantaStore } = await import('../store/vantaStore');
      useVantaStore.getState().close();
    })(),
    (async () => {
      const { useArtifactStore } = await import('../store/artifactStore');
      useArtifactStore.setState({
        artifacts: [],
        projectKey: null,
        status: 'idle',
        error: null,
        previewArtifact: null,
        previewContent: null,
        previewLoading: false,
      });
    })(),
    (async () => {
      const { useConflictStore } = await import('../store/conflictStore');
      useConflictStore.getState().clear();
    })(),
    (async () => {
      const { useBookmarkStore } = await import('../store/bookmarkStore');
      useBookmarkStore.getState().clearAll();
    })(),
    (async () => {
      const { useStreamStore } = await import('../store/streamStore');
      useStreamStore.setState({ entries: {} });
    })(),
    (async () => {
      const { useRuntimeEventStore } = await import('../store/runtimeEventStore');
      useRuntimeEventStore.setState({ buckets: {}, activeProject: null, activeThread: null });
    })(),
    (async () => {
      const { useThreadSelection } = await import('../lib/agent/thread/threadSelection');
      useThreadSelection.setState({ byProject: {}, legacyMigrated: {} });
    })(),
    (async () => {
      const { releaseThreadCache } = await import('../agent-window/canvas/threadCache');
      releaseThreadCache();
    })(),
    (async () => {
      const { clearPanelMemory } = await import('../agent-window/right/panelMemory');
      clearPanelMemory();
    })(),
    (async () => {
      const { toast } = await import('sonner');
      toast.dismiss();
    })(),
    (async () => {
      const { queryClient } = await import('../lib/queryClient');
      queryClient.clear();
    })(),
  ]);
}

/**
 * Clear sensitive caches synchronously, then reset the in-memory workspace
 * stores. Safe to call repeatedly and safe when stores were never loaded.
 */
export async function clearSensitiveWorkspaceState(): Promise<void> {
  clearSensitiveStorageSync();
  await clearStoreModules();
}
