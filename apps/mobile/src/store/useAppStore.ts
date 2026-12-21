import { create } from 'zustand';
import type { ThemeMode } from '../theme/tokens';
import { ApiError, HaruApi, probeHost, type HostConn } from '../lib/api';
import { inferHostLabel, inferScope, normalizeServerBase } from '../lib/pairing';
import { openSseStream } from '../lib/sse';
import { isActiveRunStatus } from '../lib/format';
import {
  deleteHostToken,
  loadHostToken,
  loadPreferences,
  saveDrafts,
  saveHosts,
  saveHostToken,
  saveModelPref,
  savePinnedProjects,
  savePinnedThreads,
  saveThemeMode,
} from '../lib/storage';
import type {
  AttachmentDraft,
  DatabaseProfile,
  HostProfile,
  McpSnapshot,
  PendingApproval,
  PendingPlan,
  PendingQuestion,
  PortEntry,
  Project,
  ProviderInfo,
  ProviderModelInfo,
  QueueItem,
  RemoteForward,
  RemoteServer,
  RemoteThread,
  ScheduledTask,
  ThreadDetail,
  ThreadToolPart,
} from '../lib/types';

export type ConnectionState = 'unpaired' | 'online' | 'reconnecting' | 'offline';

export interface ActivityItem {
  id: string;
  title: string;
  detail?: string;
  tone: 'ok' | 'warn' | 'err' | 'info';
  atMs: number;
}

interface AppState {
  hydrated: boolean;
  hosts: HostProfile[];
  activeHostId: string | null;
  tokens: Record<string, string>;
  connState: ConnectionState;
  connError: string | null;

  themeMode: ThemeMode;
  drawerOpen: boolean;
  modelSheetOpen: boolean;

  projects: Project[];
  providers: ProviderInfo[];
  providerModels: Record<string, ProviderModelInfo[]>;
  devices: RemoteServer[];
  forwards: RemoteForward[];
  ports: PortEntry[];
  databases: DatabaseProfile[];
  schedules: ScheduledTask[];
  mcp: McpSnapshot;
  threads: RemoteThread[];
  queue: QueueItem[];
  pinnedThreads: string[];
  pinnedProjects: string[];
  activity: ActivityItem[];

  selectedProjectDir: string | null;
  selectedProvider: string | null;
  selectedModel: string | null;
  thinkingLevel: string | null;
  runMode: 'work' | 'plan';
  worktreeEnabled: boolean;
  selectedDeviceId: string | null;

  activeThreadId: string | null;
  activeThread: ThreadDetail | null;
  loadingThread: boolean;
  liveText: string;
  liveReasoning: string;
  liveTools: ThreadToolPart[];
  pendingApprovals: PendingApproval[];
  pendingPlan: PendingPlan | null;
  pendingQuestion: PendingQuestion | null;
  composerMode: 'steer' | 'queue';
  drafts: Record<string, string>;

  init: () => Promise<void>;
  setThemeMode: (mode: ThemeMode) => void;
  setDrawerOpen: (open: boolean) => void;
  setModelSheetOpen: (open: boolean) => void;
  setSelectedProjectDir: (dir: string | null) => void;
  setModelSelection: (provider: string | null, model: string | null, thinkingLevel?: string | null) => void;
  setRunMode: (mode: 'work' | 'plan') => void;
  setWorktreeEnabled: (on: boolean) => void;
  setSelectedDeviceId: (id: string | null) => void;
  setComposerMode: (mode: 'steer' | 'queue') => void;
  setDraft: (key: string, text: string) => void;
  togglePinThread: (threadId: string) => void;
  togglePinProject: (dir: string) => void;

  pairHost: (opts: { baseUrl: string; token: string; label?: string }) => Promise<{ ok: boolean; error?: string }>;
  switchHost: (hostId: string) => Promise<void>;
  removeHost: (hostId: string) => Promise<void>;
  disconnect: () => void;
  reconnect: () => Promise<void>;
  refreshAll: () => Promise<void>;
  loadModelsForProvider: (provider: string) => Promise<void>;

  openThread: (threadId: string) => Promise<void>;
  clearActiveThread: () => void;
  refreshActiveThread: () => Promise<void>;
  startNewSession: (opts: {
    prompt: string;
    dir?: string;
    attachments?: AttachmentDraft[];
    skills?: string[];
  }) => Promise<string | null>;
  sendFollowUp: (opts: {
    prompt: string;
    attachments?: AttachmentDraft[];
    skills?: string[];
  }) => Promise<void>;
  abortActiveRun: () => Promise<void>;
  resolveApproval: (approvalId: string, approved: boolean) => Promise<void>;
  approvePlan: () => Promise<void>;
  rejectPlan: () => Promise<void>;
  answerQuestion: (answer: string, questionId?: string) => Promise<void>;
  cancelQueuedItem: (queueId: string) => Promise<void>;
  deleteThread: (threadId: string, dir?: string) => Promise<void>;
  toggleSchedule: (id: string, enabled: boolean) => Promise<void>;
  runSchedule: (id: string) => Promise<void>;
  addProject: (path: string, trusted?: boolean) => Promise<Project>;
}

let globalStreamCleanup: (() => void) | null = null;
let sessionStreamCleanup: (() => void) | null = null;
let sessionStreamId: string | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let retryTimer: ReturnType<typeof setTimeout> | null = null;
let refreshDebounce: ReturnType<typeof setTimeout> | null = null;
let threadDebounce: ReturnType<typeof setTimeout> | null = null;
let lastGlobalEventId = '';
let retryAttempt = 0;

function activeConn(state: AppState): HostConn | null {
  if (!state.activeHostId) return null;
  const host = state.hosts.find((h) => h.id === state.activeHostId);
  const token = state.tokens[state.activeHostId];
  if (!host || !token) return null;
  return { baseUrl: host.baseUrl, token };
}

function stopStreams() {
  globalStreamCleanup?.();
  globalStreamCleanup = null;
  sessionStreamCleanup?.();
  sessionStreamCleanup = null;
  sessionStreamId = null;
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (retryTimer) {
    clearTimeout(retryTimer);
    retryTimer = null;
  }
}

export const useAppStore = create<AppState>((set, get) => {
  const pushActivity = (item: Omit<ActivityItem, 'id' | 'atMs'> & { id?: string; atMs?: number }) => {
    const entry: ActivityItem = {
      id: item.id ?? `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      title: item.title,
      detail: item.detail,
      tone: item.tone,
      atMs: item.atMs ?? Date.now(),
    };
    set((s) => ({
      activity: [entry, ...s.activity.filter((a) => a.id !== entry.id)].slice(0, 60),
    }));
  };

  const scheduleRefresh = () => {
    if (refreshDebounce) return;
    refreshDebounce = setTimeout(() => {
      refreshDebounce = null;
      void get().refreshAll();
    }, 300);
  };

  const scheduleThreadRefresh = () => {
    if (threadDebounce) return;
    threadDebounce = setTimeout(() => {
      threadDebounce = null;
      void get().refreshActiveThread();
    }, 280);
  };

  const syncSessionStream = () => {
    const state = get();
    const conn = activeConn(state);
    const thread = state.activeThread;
    if (!conn || !thread) {
      sessionStreamCleanup?.();
      sessionStreamCleanup = null;
      sessionStreamId = null;
      return;
    }
    const runs = thread.runs || [];
    const liveRun = [...runs].reverse().find((r) => isActiveRunStatus(r.status));
    const targetSid = liveRun?.session_id;
    if (!targetSid) {
      sessionStreamCleanup?.();
      sessionStreamCleanup = null;
      sessionStreamId = null;
      return;
    }
    if (sessionStreamId === targetSid && sessionStreamCleanup) return;

    sessionStreamCleanup?.();
    sessionStreamId = targetSid;
    sessionStreamCleanup = openSseStream({
      url: `${conn.baseUrl}/api/v1/sessions/${encodeURIComponent(targetSid)}/events`,
      token: conn.token,
      onEvent: (msg) => {
        const raw = msg.data && typeof msg.data === 'object' ? (msg.data as Record<string, unknown>) : {};
        const name = (msg.event && msg.event !== 'message' ? msg.event : String(raw.event || '')) || '';
        const payload = (raw.payload && typeof raw.payload === 'object' ? raw.payload : raw) as Record<
          string,
          unknown
        >;
        if (name === 'session.text.delta') {
          set((s) => ({ liveText: s.liveText + String(payload.text || '') }));
        } else if (name === 'session.text.ended') {
          const text = String(payload.text || '');
          if (text) set({ liveText: text });
          scheduleThreadRefresh();
        } else if (name === 'session.reasoning.delta') {
          set((s) => ({ liveReasoning: s.liveReasoning + String(payload.text || '') }));
        } else if (
          name === 'session.tool.started' ||
          name === 'session.tool.success' ||
          name === 'session.tool.failed'
        ) {
          const toolId = String(payload.call_id || payload.id || `${payload.name || 'tool'}:${Date.now()}`);
          const status =
            name === 'session.tool.started' ? 'running' : name === 'session.tool.failed' ? 'error' : 'ok';
          set((s) => {
            const next = [...s.liveTools];
            const idx = next.findIndex((t) => (t.id || t.call_id) === toolId);
            if (idx >= 0) {
              next[idx] = {
                ...next[idx],
                status,
                output: String(payload.output || payload.error || next[idx].output || ''),
              };
            } else {
              next.push({
                id: toolId,
                name: String(payload.name || 'tool'),
                status,
                input: (payload.input as Record<string, unknown>) || {},
                output: String(payload.output || payload.error || ''),
              });
            }
            return { liveTools: next };
          });
        } else if (
          name === 'session.plan.awaiting' ||
          name === 'agent-stream:tool_approval_pending' ||
          name === 'agent-stream:tool_approval_resolved' ||
          name === 'session.notice'
        ) {
          scheduleThreadRefresh();
        } else if (name === 'session.finish' || name === 'session.error') {
          set({ liveText: '', liveReasoning: '', liveTools: [] });
          scheduleThreadRefresh();
          scheduleRefresh();
        }
      },
      onError: () => {
        // Re-synced when global stream or poll ticks
      },
    });
  };

  const startLive = () => {
    stopStreams();
    const conn = activeConn(get());
    if (!conn) return;

    const connectGlobal = () => {
      const currentConn = activeConn(get());
      if (!currentConn) return;
      globalStreamCleanup?.();
      const url = lastGlobalEventId
        ? `${currentConn.baseUrl}/api/v1/events?last_event_id=${encodeURIComponent(lastGlobalEventId)}`
        : `${currentConn.baseUrl}/api/v1/events`;

      globalStreamCleanup = openSseStream({
        url,
        token: currentConn.token,
        lastEventId: lastGlobalEventId || undefined,
        onOpen: () => {
          retryAttempt = 0;
          set({ connState: 'online', connError: null });
          void get().refreshAll();
        },
        onEvent: (msg) => {
          if (msg.id) lastGlobalEventId = msg.id;
          const raw = msg.data && typeof msg.data === 'object' ? (msg.data as Record<string, unknown>) : {};
          const evtName = String(raw.event || msg.event || 'event');
          if (evtName === 'resync') {
            scheduleRefresh();
            return;
          }
          if (
            evtName.includes('finish') ||
            evtName.includes('error') ||
            evtName.includes('approval') ||
            evtName.includes('plan') ||
            evtName.includes('supervision') ||
            evtName.includes('scheduled') ||
            evtName.includes('queued')
          ) {
            pushActivity({
              id: msg.id || undefined,
              title: evtName,
              tone: evtName.includes('error') || evtName.includes('fail') ? 'err' : evtName.includes('approval') || evtName.includes('gate') ? 'warn' : 'ok',
            });
          }
          scheduleRefresh();
          if (get().activeThreadId) scheduleThreadRefresh();
        },
        onError: (status) => {
          if (status === 401) {
            set({ connState: 'offline', connError: 'Pairing token rejected. Re-pair this device.' });
            stopStreams();
            return;
          }
          retryAttempt += 1;
          set({
            connState: retryAttempt >= 3 ? 'offline' : 'reconnecting',
            connError: retryAttempt >= 3 ? 'Desktop may be asleep or unreachable' : null,
          });
          const delay = Math.min(10_000, 1000 * Math.pow(2, Math.min(retryAttempt, 3)));
          retryTimer = setTimeout(connectGlobal, delay);
        },
      });
    };

    connectGlobal();
    pollTimer = setInterval(() => {
      void get().refreshAll();
      if (get().activeThreadId) void get().refreshActiveThread();
    }, 15_000);
  };

  return {
    hydrated: false,
    hosts: [],
    activeHostId: null,
    tokens: {},
    connState: 'unpaired',
    connError: null,

    themeMode: 'dark',
    drawerOpen: false,
    modelSheetOpen: false,

    projects: [],
    providers: [],
    providerModels: {},
    devices: [],
    forwards: [],
    ports: [],
    databases: [],
    schedules: [],
    mcp: { servers: [], tools: [] },
    threads: [],
    queue: [],
    pinnedThreads: [],
    pinnedProjects: [],
    activity: [],

    selectedProjectDir: null,
    selectedProvider: null,
    selectedModel: null,
    thinkingLevel: null,
    runMode: 'work',
    worktreeEnabled: false,
    selectedDeviceId: null,

    activeThreadId: null,
    activeThread: null,
    loadingThread: false,
    liveText: '',
    liveReasoning: '',
    liveTools: [],
    pendingApprovals: [],
    pendingPlan: null,
    pendingQuestion: null,
    composerMode: 'steer',
    drafts: {},

    init: async () => {
      if (get().hydrated) return;
      // Aleph account auth owns data loading now. The legacy pairing-token
      // host flow never auto-connects, fetches, or opens SSE on startup.
      const prefs = await loadPreferences();
      set({
        hydrated: true,
        hosts: [],
        activeHostId: null,
        tokens: {},
        connState: 'unpaired',
        connError: null,
        themeMode: prefs.themeMode,
        pinnedThreads: prefs.pinnedThreads,
        pinnedProjects: prefs.pinnedProjects,
        drafts: prefs.drafts,
        selectedProvider: prefs.provider,
        selectedModel: prefs.model,
        thinkingLevel: prefs.thinkingLevel,
      });
    },

    setThemeMode: (mode) => {
      set({ themeMode: mode });
      void saveThemeMode(mode);
    },

    setDrawerOpen: (open) => set({ drawerOpen: open }),
    setModelSheetOpen: (open) => set({ modelSheetOpen: open }),
    setSelectedProjectDir: (dir) => set({ selectedProjectDir: dir }),

    setModelSelection: (provider, model, thinkingLevel) => {
      set((s) => ({
        selectedProvider: provider,
        selectedModel: model,
        thinkingLevel: thinkingLevel !== undefined ? thinkingLevel : s.thinkingLevel,
      }));
      const next = get();
      void saveModelPref(next.selectedProvider, next.selectedModel, next.thinkingLevel);
    },

    setRunMode: (mode) => set({ runMode: mode }),
    setWorktreeEnabled: (on) => set({ worktreeEnabled: on }),
    setSelectedDeviceId: (id) => set({ selectedDeviceId: id }),
    setComposerMode: (mode) => set({ composerMode: mode }),

    setDraft: (key, text) => {
      set((s) => {
        const next = { ...s.drafts };
        if (text) next[key] = text;
        else delete next[key];
        void saveDrafts(next);
        return { drafts: next };
      });
    },

    togglePinThread: (threadId) => {
      set((s) => {
        const exists = s.pinnedThreads.includes(threadId);
        const next = exists
          ? s.pinnedThreads.filter((id) => id !== threadId)
          : [threadId, ...s.pinnedThreads];
        void savePinnedThreads(next);
        return { pinnedThreads: next };
      });
    },

    togglePinProject: (dir) => {
      set((s) => {
        const exists = s.pinnedProjects.includes(dir);
        const next = exists ? s.pinnedProjects.filter((p) => p !== dir) : [dir, ...s.pinnedProjects];
        void savePinnedProjects(next);
        return { pinnedProjects: next };
      });
    },

    pairHost: async ({ baseUrl, token, label }) => {
      const normalized = normalizeServerBase(baseUrl);
      const cleanToken = token.trim();
      if (!normalized) return { ok: false, error: 'Enter a valid http:// or https:// host address.' };
      if (!cleanToken) return { ok: false, error: 'Enter a pairing token from Aleph Settings → Remote.' };

      const probe = await probeHost(normalized, cleanToken);
      if (!probe.ok) return { ok: false, error: probe.error || 'Could not verify pairing.' };

      const existing = get().hosts.find((h) => h.baseUrl === normalized);
      const id = existing?.id ?? `host-${Date.now().toString(36)}`;
      const profile: HostProfile = {
        id,
        label: label?.trim() || existing?.label || inferHostLabel(normalized),
        baseUrl: normalized,
        scope: inferScope(normalized),
        version: probe.version,
        lastConnectedAtMs: Date.now(),
      };

      await saveHostToken(id, cleanToken);
      const nextHosts = [profile, ...get().hosts.filter((h) => h.id !== id)];
      await saveHosts(nextHosts, id);

      lastGlobalEventId = '';
      set((s) => ({
        hosts: nextHosts,
        activeHostId: id,
        tokens: { ...s.tokens, [id]: cleanToken },
        connState: 'online',
        connError: null,
        activeThreadId: null,
        activeThread: null,
      }));
      await get().refreshAll();
      startLive();
      return { ok: true };
    },

    switchHost: async (hostId) => {
      const host = get().hosts.find((h) => h.id === hostId);
      if (!host) return;
      let token = get().tokens[hostId];
      if (!token) {
        const loaded = await loadHostToken(hostId);
        if (loaded) token = loaded;
      }
      if (!token) return;
      stopStreams();
      lastGlobalEventId = '';
      await saveHosts(get().hosts, hostId);
      set((s) => ({
        activeHostId: hostId,
        tokens: { ...s.tokens, [hostId]: token },
        connState: 'reconnecting',
        connError: null,
        activeThreadId: null,
        activeThread: null,
        projects: [],
        threads: [],
        devices: [],
        schedules: [],
      }));
      await get().refreshAll();
      startLive();
    },

    removeHost: async (hostId) => {
      await deleteHostToken(hostId);
      const nextHosts = get().hosts.filter((h) => h.id !== hostId);
      const wasActive = get().activeHostId === hostId;
      const nextActive = wasActive ? nextHosts[0]?.id ?? null : get().activeHostId;
      await saveHosts(nextHosts, nextActive);
      const tokens = { ...get().tokens };
      delete tokens[hostId];
      if (wasActive) {
        stopStreams();
        set({
          hosts: nextHosts,
          activeHostId: nextActive,
          tokens,
          connState: nextActive ? 'reconnecting' : 'unpaired',
          activeThreadId: null,
          activeThread: null,
          projects: [],
          threads: [],
          devices: [],
          schedules: [],
        });
        if (nextActive) {
          await get().refreshAll();
          startLive();
        }
      } else {
        set({ hosts: nextHosts, tokens });
      }
    },

    disconnect: () => {
      stopStreams();
      if (refreshDebounce) {
        clearTimeout(refreshDebounce);
        refreshDebounce = null;
      }
      if (threadDebounce) {
        clearTimeout(threadDebounce);
        threadDebounce = null;
      }
      lastGlobalEventId = '';
      retryAttempt = 0;
      set({
        hosts: [],
        activeHostId: null,
        tokens: {},
        connState: 'unpaired',
        connError: null,
        drawerOpen: false,
        modelSheetOpen: false,
        projects: [],
        providers: [],
        providerModels: {},
        devices: [],
        forwards: [],
        ports: [],
        databases: [],
        schedules: [],
        mcp: { servers: [], tools: [] },
        threads: [],
        queue: [],
        activity: [],
        selectedDeviceId: null,
        activeThreadId: null,
        activeThread: null,
        loadingThread: false,
        liveText: '',
        liveReasoning: '',
        liveTools: [],
        pendingApprovals: [],
        pendingPlan: null,
        pendingQuestion: null,
      });
    },

    reconnect: async () => {
      set({ connState: 'reconnecting', connError: null });
      await get().refreshAll();
      startLive();
    },

    refreshAll: async () => {
      const conn = activeConn(get());
      if (!conn) return;
      try {
        const [boot, threadsRes, queueRes] = await Promise.all([
          HaruApi.bootstrap(conn),
          HaruApi.threads(conn),
          HaruApi.queue(conn),
        ]);
        set((s) => {
          const validProject =
            s.selectedProjectDir && boot.projects.some((p) => p.path === s.selectedProjectDir)
              ? s.selectedProjectDir
              : boot.projects[0]?.path ?? threadsRes.threads[0]?.project_dir ?? null;

          const readyProvider =
            s.selectedProvider && boot.providers.some((p) => p.provider === s.selectedProvider && p.has_key)
              ? s.selectedProvider
              : boot.providers.find((p) => p.has_key)?.provider ?? s.selectedProvider;

          const activeProvObj = boot.providers.find((p) => p.provider === readyProvider);
          const model = s.selectedModel ?? activeProvObj?.model ?? null;

          return {
            connState: 'online',
            connError: null,
            projects: boot.projects,
            providers: boot.providers,
            devices: boot.devices,
            forwards: boot.forwards,
            ports: boot.ports,
            databases: boot.databases,
            schedules: boot.schedules,
            mcp: boot.mcp,
            threads: threadsRes.threads,
            queue: queueRes.queue,
            selectedProjectDir: validProject,
            selectedProvider: readyProvider,
            selectedModel: model,
            thinkingLevel: s.thinkingLevel ?? activeProvObj?.thinking_level ?? null,
          };
        });
      } catch (err) {
        if (err instanceof ApiError && err.status === 401) {
          stopStreams();
          set({ connState: 'offline', connError: err.message });
        } else {
          set((s) => ({
            connState: s.connState === 'online' ? 'reconnecting' : 'offline',
            connError: err instanceof Error ? err.message : 'Unable to reach desktop',
          }));
        }
      }
    },

    loadModelsForProvider: async (provider) => {
      const conn = activeConn(get());
      if (!conn || !provider) return;
      try {
        const res = await HaruApi.providerModels(conn, provider);
        set((s) => ({
          providerModels: { ...s.providerModels, [provider]: res.models || [] },
        }));
      } catch {
        // leave empty on failure
      }
    },

    openThread: async (threadId) => {
      set({
        activeThreadId: threadId,
        activeThread: null,
        loadingThread: true,
        liveText: '',
        liveReasoning: '',
        liveTools: [],
        pendingApprovals: [],
        pendingPlan: null,
        pendingQuestion: null,
      });
      await get().refreshActiveThread();
    },

    clearActiveThread: () => {
      sessionStreamCleanup?.();
      sessionStreamCleanup = null;
      sessionStreamId = null;
      set({
        activeThreadId: null,
        activeThread: null,
        loadingThread: false,
        liveText: '',
        liveReasoning: '',
        liveTools: [],
        pendingApprovals: [],
        pendingPlan: null,
        pendingQuestion: null,
      });
    },

    refreshActiveThread: async () => {
      const conn = activeConn(get());
      const threadId = get().activeThreadId;
      if (!conn || !threadId) return;
      try {
        const detail = await HaruApi.thread(conn, threadId);
        if (get().activeThreadId !== threadId) return;

        const runs = detail.runs || [];
        const liveRun = [...runs].reverse().find((r) => isActiveRunStatus(r.status));
        let pendingApprovals: PendingApproval[] = [];
        let pendingPlan: PendingPlan | null = null;
        let pendingQuestion: PendingQuestion | null = null;

        if (liveRun?.session_id) {
          try {
            const gates = await HaruApi.pendingGates(conn, liveRun.session_id);
            pendingApprovals = gates.approvals || [];
            pendingPlan = gates.plan || null;
          } catch {
            // ignore
          }
          try {
            pendingQuestion = await HaruApi.pendingQuestion(conn, liveRun.session_id);
          } catch {
            pendingQuestion = null;
          }
        }

        set({
          activeThread: detail,
          loadingThread: false,
          pendingApprovals,
          pendingPlan,
          pendingQuestion,
        });
        syncSessionStream();
      } catch (err) {
        if (get().activeThreadId === threadId) {
          set({ loadingThread: false });
          if (err instanceof ApiError && err.status === 404) {
            set({ activeThreadId: null, activeThread: null });
          }
        }
      }
    },

    startNewSession: async ({ prompt, dir, attachments, skills }) => {
      const state = get();
      const conn = activeConn(state);
      const targetDir = dir || state.selectedProjectDir || state.projects[0]?.path;
      if (!conn || !targetDir) return null;

      const res = await HaruApi.startRun(conn, {
        dir: targetDir,
        prompt,
        provider: state.selectedProvider,
        model: state.selectedModel,
        thinking_level: state.thinkingLevel,
        thinking_mode: state.thinkingLevel ? 'enabled' : undefined,
        mode: state.runMode === 'plan' ? 'plan' : 'build',
        create_worktree: state.worktreeEnabled,
        remote_server_id: state.selectedDeviceId,
        skills,
        attachments: attachments?.map((a) => ({ path: a.path, media_type: a.media_type })),
        fresh: true,
        auto_approve_plan: state.runMode !== 'plan',
      });

      const threadId = res.thread_id || res.session_id;
      await get().refreshAll();
      await get().openThread(threadId);
      return threadId;
    },

    sendFollowUp: async ({ prompt, attachments, skills }) => {
      const state = get();
      const conn = activeConn(state);
      const thread = state.activeThread;
      if (!conn || !thread) return;

      const runs = thread.runs || [];
      const activeRun = [...runs].reverse().find((r) => isActiveRunStatus(r.status));
      if (activeRun && state.composerMode === 'steer' && (!attachments || attachments.length === 0)) {
        const receipt = await HaruApi.steerRun(conn, activeRun.session_id, prompt);
        if (receipt.status !== 'undelivered' && receipt.steered !== false) {
          await get().refreshActiveThread();
          return;
        }
        set({ composerMode: 'queue' });
      }

      await HaruApi.startRun(conn, {
        dir: thread.project_dir,
        thread_id: thread.thread_id,
        prompt,
        worktree: thread.worktree?.worktree_dir,
        remote_server_id: thread.remote_server_id ?? state.selectedDeviceId,
        provider: state.selectedProvider,
        model: state.selectedModel,
        thinking_level: state.thinkingLevel,
        mode: state.runMode === 'plan' ? 'plan' : 'build',
        skills,
        attachments: attachments?.map((a) => ({ path: a.path, media_type: a.media_type })),
        fresh: false,
        auto_approve_plan: state.runMode !== 'plan',
      });

      await get().refreshActiveThread();
      await get().refreshAll();
    },

    abortActiveRun: async () => {
      const state = get();
      const conn = activeConn(state);
      const runs = state.activeThread?.runs || [];
      const activeRun = [...runs].reverse().find((r) => isActiveRunStatus(r.status));
      if (!conn || !activeRun) return;
      await HaruApi.abortRun(conn, activeRun.session_id);
      await get().refreshActiveThread();
    },

    resolveApproval: async (approvalId, approved) => {
      const state = get();
      const conn = activeConn(state);
      const activeRun = [...(state.activeThread?.runs || [])].reverse().find((r) => isActiveRunStatus(r.status));
      if (!conn || !activeRun) return;
      await HaruApi.resolveApproval(conn, activeRun.session_id, approvalId, approved);
      await get().refreshActiveThread();
    },

    approvePlan: async () => {
      const state = get();
      const conn = activeConn(state);
      const activeRun = [...(state.activeThread?.runs || [])].reverse().find((r) => isActiveRunStatus(r.status));
      if (!conn || !activeRun) return;
      await HaruApi.approvePlan(conn, activeRun.session_id);
      await get().refreshActiveThread();
    },

    rejectPlan: async () => {
      const state = get();
      const conn = activeConn(state);
      const activeRun = [...(state.activeThread?.runs || [])].reverse().find((r) => isActiveRunStatus(r.status));
      if (!conn || !activeRun) return;
      await HaruApi.rejectPlan(conn, activeRun.session_id);
      await get().refreshActiveThread();
    },

    answerQuestion: async (answer, questionId) => {
      const state = get();
      const conn = activeConn(state);
      const activeRun = [...(state.activeThread?.runs || [])].reverse().find((r) => isActiveRunStatus(r.status));
      if (!conn || !activeRun) return;
      await HaruApi.answerQuestion(conn, activeRun.session_id, {
        answer,
        question_id: questionId,
        provider: state.selectedProvider ?? undefined,
        model: state.selectedModel ?? undefined,
      });
      await get().refreshActiveThread();
    },

    cancelQueuedItem: async (queueId) => {
      const conn = activeConn(get());
      if (!conn) return;
      await HaruApi.cancelQueue(conn, queueId);
      await get().refreshAll();
    },

    deleteThread: async (threadId, dir) => {
      const conn = activeConn(get());
      if (!conn) return;
      await HaruApi.deleteThread(conn, threadId, dir);
      if (get().activeThreadId === threadId) {
        get().clearActiveThread();
      }
      await get().refreshAll();
    },

    toggleSchedule: async (id, enabled) => {
      const conn = activeConn(get());
      if (!conn) return;
      const updated = await HaruApi.toggleSchedule(conn, id, enabled);
      set((s) => ({
        schedules: s.schedules.map((item) => (item.id === id ? updated : item)),
      }));
    },

    runSchedule: async (id) => {
      const conn = activeConn(get());
      if (!conn) return;
      const updated = await HaruApi.runSchedule(conn, id);
      set((s) => ({
        schedules: s.schedules.map((item) => (item.id === id ? updated : item)),
      }));
      await get().refreshAll();
    },

    addProject: async (path, trusted = true) => {
      const conn = activeConn(get());
      if (!conn) throw new Error('Connect to a Aleph Desktop first');
      const project = await HaruApi.addProject(conn, path, trusted);
      await get().refreshAll();
      set({ selectedProjectDir: project.path });
      return project;
    },
  };
});

export function getActiveConn(): HostConn | null {
  return activeConn(useAppStore.getState());
}
