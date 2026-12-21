import { StateCreator } from 'zustand';
import { invoke } from '../lib/transport';
import { HaruStore, AppSlice, GitStatus, GitFileEntry, AppConfig, DockerContainer, DockerContainerStats } from './types';
import { isDarkTheme, coerceCustomTheme } from '../lib/theme/themes';
import { DEFAULT_SHORTCUTS } from '../lib/keybindings/defaults';

export const createAppSlice: StateCreator<
    HaruStore,
    [['zustand/persist', unknown]],
    [],
    AppSlice
> = (set, get) => ({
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
    loadConfig: async () => {
        try {
            const cfg = await invoke<AppConfig>('get_config');
            let loadedTheme = cfg.theme || 'dark';
            if (loadedTheme === 'jade' || loadedTheme === 'ocean') {
                loadedTheme = 'dark';
            }
            const cfgThemeMode = cfg.theme_mode;
            const themeMode: 'light' | 'dark' | 'system' =
                cfgThemeMode === 'light' || cfgThemeMode === 'dark' || cfgThemeMode === 'system'
                    ? cfgThemeMode
                    : isDarkTheme(loadedTheme) ? 'dark' : 'light';
            const darkThemeId =
                typeof cfg.dark_theme === 'string' && cfg.dark_theme
                    ? cfg.dark_theme
                    : isDarkTheme(loadedTheme) && loadedTheme !== 'dark'
                        ? loadedTheme
                        : 'crew';
            const lightThemeId =
                typeof cfg.light_theme === 'string' && cfg.light_theme
                    ? cfg.light_theme
                    : !isDarkTheme(loadedTheme) ? loadedTheme : 'light';
            const customDarkTheme = coerceCustomTheme(cfg.custom_dark_theme);
            const customLightTheme = coerceCustomTheme(cfg.custom_light_theme);
            set({
                config: cfg,
                theme: loadedTheme,
                themeMode,
                darkThemeId,
                lightThemeId,
                customDarkTheme,
                customLightTheme,
                agentReadOnly: cfg.agent_readonly ?? false,
                agentReplyFirst: cfg.agent_reply_first ?? true,
                agentStreaming: cfg.agent_streaming ?? true,
            });
            get().applyEffectiveTheme();
        } catch (e) {
            console.error('Failed to load config', e);
        }
    },
    updateConfig: async (key, value) => {
        try {
            await invoke('set_config', { key, value });
            await get().loadConfig();
            get().addNotification(`Config updated: ${key}`, 'success');
        } catch (e: unknown) {
            get().addNotification(`Failed config update: ${String(e)}`, 'error');
        }
    },
    loadGitStatus: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const present = await invoke<boolean>('git_is_repo', { dir });
            set({ gitRepoPresent: present });

            const status = await invoke<GitStatus | null>('git_status', { dir });
            set({ gitStatus: status });
        } catch (e) {
            console.error('Failed to fetch Git status', e);
        }
    },
    loadGitFileList: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const files = await invoke<GitFileEntry[]>('git_file_list', { dir });
            set({ gitFileList: files });
        } catch (e) {
            console.error('Failed to fetch Git files', e);
        }
    },
    loadGitDiff: async (path) => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const diff = await invoke<string[]>('git_diff', { dir, path });
            set({ gitDiffLines: diff, gitActiveFile: path });
        } catch (e: unknown) {
            get().addNotification(`Failed to get diff: ${String(e)}`, 'error');
        }
    },
    loadGitBranches: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const branches = await invoke<string[]>('git_branches', { dir });
            set({ gitBranches: branches });
        } catch (e) {
            console.error('Failed to fetch branches', e);
        }
    },
    loadGitLogRich: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const logs = await invoke<string[]>('git_log_rich', { dir });
            set({ gitLogRich: logs });
        } catch (e) {
            console.error('Failed to fetch rich git logs', e);
        }
    },
    loadGitStash: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            const stashes = await invoke<string[]>('git_stash', { dir });
            set({ gitStashes: stashes });
        } catch (e) {
            console.error('Failed to fetch git stashes', e);
        }
    },
    loadDockerContainers: async () => {
        const dir = get().currentDir;
        if (!dir) return;
        try {
            // The backend answers with a `docker_not_running` marker object
            // instead of a list when the daemon is unreachable.
            const result = await invoke<DockerContainer[] | { error: string }>('get_docker_containers', { workingDir: dir });
            if (result && typeof result === 'object' && !Array.isArray(result) && result.error === 'docker_not_running') {
                set({ dockerContainers: [] });
            } else {
                set({ dockerContainers: Array.isArray(result) ? result : [] });
            }
        } catch (e) {
            console.error('Failed to fetch Docker containers', e);
            set({ dockerContainers: [] });
        }
    },
    getContainerStats: async (id: string) => {
        try {
            return await invoke<DockerContainerStats>('docker_container_stats', { id });
        } catch (e) {
            console.error('Failed to get container stats', e);
            return null;
        }
    },
    getContainerLogs: async (id: string, tail?: number) => {
        try {
            return await invoke<string[]>('docker_container_logs', { id, tail: tail || 100 });
        } catch (e) {
            console.error('Failed to get container logs', e);
            return [];
        }
    },
    profile: {
        displayName: 'Haru Pro User',
        avatarColor: '#10b981',
        hasOnboarded: false,
        plan: 'pro',
        aiQuotaUsed: 0,
        aiQuotaLimit: 100000,
        aiEditApiKey: '',
        aiEditApiProvider: 'openai',
    },
    setProfile: (p) => set(s => {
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
    loadChatHistory: async () => {
        const dir = get().currentDir;
        if (!dir) {
            set({ pilotChatHistory: [] });
            return;
        }
        try {
            // Fresh-session model: the chat timeline IS the project's full
            // message history (every message = its own harness session).
            // harness_history returns newest-first; reverse for the timeline.
            const { harnessHistory } = await import('../lib/api/harness');
            const history = await harnessHistory(dir, 400);
            const messages = history
                .map((m) => ({
                    id: Number(`${m.started_at_ms}${String(Math.abs(m.seq))}`),
                    role: m.role as 'user' | 'assistant',
                    content: m.content ?? '',
                    timestamp: m.ts || m.started_at_ms,
                    sessionId: m.session_id,
                    goal: m.goal,
                }))
                .reverse();
            const lastAsst = [...history].reverse().find((m) => m.role === 'assistant');
            const tasks: Array<{ id: string; description: string; file?: string; done: boolean }> = [];
            if (lastAsst?.content) {
                let idx = 0;
                for (const line of lastAsst.content.split('\n')) {
                    const match = line.match(/^[\s]*[-*]\s*\[([ xX])\]\s*(.+)$/);
                    if (match) {
                        const isDone = match[1].toLowerCase() === 'x';
                        const rawDesc = match[2].trim();
                        const fileMatch = rawDesc.match(/`([^`]+)`/);
                        tasks.push({
                            id: `task-${idx++}-${rawDesc.slice(0, 12).replace(/\W+/g, '')}`,
                            description: rawDesc,
                            file: fileMatch ? fileMatch[1] : undefined,
                            done: isDone,
                        });
                    }
                }
            }
            set({ pilotChatHistory: messages, ...(tasks.length > 0 ? { taskList: tasks } : {}) });
        } catch (e) {
            console.error('Failed to load chat history', e);
            set({ pilotChatHistory: [] });
        }
    },
    addPilotChatMessage: async (role, content, command, status, activities) => {
        // Local-optimistic: the backend persists real chat.turns through the
        // harness sessions themselves; the UI timeline updates instantly.
        const id = Date.now() + Math.floor(Math.random() * 1000);
        set((s) => ({
            pilotChatHistory: [
                ...s.pilotChatHistory,
                {
                    id,
                    role,
                    content: content ?? '',
                    command,
                    status: status || 'done',
                    activities,
                    timestamp: Date.now(),
                },
            ],
        }));
        return id;
    },
    updatePilotChatMessage: async (id, status, output, exitCode, editedCommand?, activities?, content?) => {
        set((state) => ({
            pilotChatHistory: state.pilotChatHistory.map((msg) => {
                if (msg.id !== id) return msg;
                const next: typeof msg = { ...msg };
                if (status !== undefined) next.status = status;
                if (output !== undefined) next.output = output;
                if (exitCode !== undefined) next.exit_code = exitCode;
                if (editedCommand !== undefined) next.command = editedCommand;
                if (activities !== undefined) next.activities = activities;
                if (content !== undefined) next.content = content;
                return next;
            }),
        }));
    },
    setMessageParts: (id, parts) => {
        set(state => ({
            pilotChatHistory: state.pilotChatHistory.map(msg =>
                msg.id === id ? { ...msg, parts } : msg
            )
        }));
    },
    clearChatHistory: async () => {
        set({ pilotChatHistory: [] });
    },
    pilotExecutionMode: 'partial',
    setPilotExecutionMode: (mode) => set({ pilotExecutionMode: mode }),
    pilotMode: 'agent',
    setPilotMode: (mode) => set({ pilotMode: mode }),
    buildPhase: 'idle',
    setBuildPhase: (phase) => set({ buildPhase: phase }),
    harnessSessionId: null,
    setHarnessSessionId: (id) => set({ harnessSessionId: id }),
    agentReadOnly: false,
    setAgentReadOnly: (flag) => set({ agentReadOnly: flag }),
    agentReplyFirst: true,
    setAgentReplyFirst: (flag) => set({ agentReplyFirst: flag }),
    agentStreaming: true,
    setAgentStreaming: (flag) => set({ agentStreaming: flag }),
    pendingQuestion: null,
    setPendingQuestion: (q) => set({ pendingQuestion: q }),
    taskList: [],
    addTask: (description, file) => set((s) => ({
      taskList: [...s.taskList, { id: `task-${Date.now()}-${Math.random().toString(36).slice(2,6)}`, description, file, done: false }]
    })),
    toggleTask: (id) => set((s) => ({
      taskList: s.taskList.map(t => t.id === id ? { ...t, done: !t.done } : t)
    })),
    clearTasks: () => set({ taskList: [] }),
    updateTaskList: (tasks) => set({ taskList: tasks }),
    shortcuts: { ...DEFAULT_SHORTCUTS },
    updateShortcut: (key, value) => set(s => ({
        shortcuts: { ...s.shortcuts, [key]: value }
    })),
    checkForUpdates: async () => {
        await new Promise((resolve) => setTimeout(resolve, 1500));
    },
    repoContextStatus: 'idle',
    repoContextError: null,
    setRepoContextStatus: (status) => set({
        repoContextStatus: status,
        repoContextError: status === 'error' ? get().repoContextError : null,
    }),
    setRepoContextError: (error: string | null) => set({
        repoContextError: error,
        repoContextStatus: error ? 'error' : 'idle',
    }),
    autoProvider: true,
    setAutoProvider: (flag) => set({ autoProvider: flag }),
    requirementsBrief: '',
    setRequirementsBrief: (brief) => set({ requirementsBrief: brief }),
    contextUsage: null,
    sessionTotalCost: 0,
    sessionTotalTokens: 0,
    setContextUsage: (usage) => set((state) => ({
        contextUsage: usage,
        sessionTotalCost: state.sessionTotalCost + (usage.cost || 0),
        sessionTotalTokens: state.sessionTotalTokens + (usage.totalTokens || 0),
    })),
});
