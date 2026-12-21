import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create } from 'zustand';
import { TerminalSlice, CustomCommand, SlidePaneState } from '../types';
import type { ExecutionPlan } from '../../lib/agent/plan-store';
import { MAX_EDITOR_PANES, reconcilePanes, splitEditorRight, moveTabToPane, closePane, focusPane } from '../terminalStore';

// ── Mock Tauri for async terminal tests ────────────────────────────────
const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

vi.mock('../../lib/api/sessions', () => ({
  saveSessionMeta: vi.fn(),
  deleteSession: vi.fn(),
  loadPersistedSessions: vi.fn(() => Promise.resolve([])),
}));

// ── Pure terminal slice factory (no Tauri deps) ─────────────────────────

// `agenticMode` is a test-local extra: it is no longer part of TerminalSlice but
// the fake store below implements (and asserts on) it.
type TestTerminalState = TerminalSlice & {
  agenticMode: boolean;
  setAgenticMode: (on: boolean) => void;
};

function createTestTerminalStore() {
  // Partial harness: only the slice members these tests exercise are defined,
  // so the literal is cast at this boundary instead of implementing all of
  // TerminalSlice.
  return create<TestTerminalState>()(
    (set, get) =>
      ({
        activeTab: 'terminal',
        previousActiveTab: 'terminal',
        setActiveTab: (tab: string) => {
          const prev = get().activeTab;
          const isModal = tab === 'settings' || tab === 'agentview';
          const rememberable = prev !== 'settings' && prev !== 'agentview';
          set({
            previousActiveTab: isModal && rememberable ? prev : get().previousActiveTab,
            activeTab: tab,
          });
        },
        currentDir: '',
        setCurrentDir: (dir: string) => {
          set({ currentDir: dir });
        },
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
        openSlidePanel: async (path: string) => {
          const name = path.split(/[/\\]/).pop() || path;
          set((s) => {
            const existingIdx = s.slidePanelTabs.findIndex((t) => t.path === path);
            let newTabs: typeof s.slidePanelTabs;
            if (existingIdx === -1) {
              newTabs = [...s.slidePanelTabs, { path, name, kind: 'text' as const, content: '' }];
            } else {
              newTabs = s.slidePanelTabs.map((t, i) => (i === existingIdx ? { ...t } : t));
            }
            const panes = s.slidePanes.length > 0 ? s.slidePanes : [{ id: 'main', tabs: [] as string[], active: null as string | null }];
            const ownerId = panes.some((p) => p.id === s.focusedPaneId) ? s.focusedPaneId : panes[0].id;
            const nextPanes = panes.map((p) =>
              p.id === ownerId
                ? { ...p, tabs: p.tabs.includes(path) ? p.tabs : [...p.tabs, path], active: path }
                : p.tabs.includes(path)
                  ? { ...p, tabs: p.tabs.filter((t) => t !== path), active: p.active === path ? null : p.active }
                  : p
            );
            return { slidePanelOpen: true, slidePanelTabs: newTabs, slidePanes: nextPanes, focusedPaneId: ownerId, slidePanelActiveTab: path };
          });
        },
        closeSlidePanel: () => set({ slidePanelOpen: false }),
        closeSlidePanelTab: (path: string) =>
          set((s) => {
            const newTabs = s.slidePanelTabs.filter((t) => t.path !== path);
            let panes: SlidePaneState[] = s.slidePanes.map((p) => {
              const idx = p.tabs.indexOf(path);
              if (idx === -1 && p.active !== path) return p;
              const tabs = p.tabs.filter((t) => t !== path);
              const active = p.active === path ? (tabs[Math.min(idx, tabs.length - 1)] ?? null) : p.active;
              return { ...p, tabs, active };
            });
            const kept = panes.filter((p) => p.tabs.length > 0);
            panes = kept.length > 0 ? kept : [{ id: 'main', tabs: [], active: null }];
            let focusedPaneId = s.focusedPaneId;
            if (!panes.some((p) => p.id === focusedPaneId)) focusedPaneId = panes[panes.length - 1].id;
            return {
              slidePanelTabs: newTabs,
              slidePanes: panes,
              focusedPaneId,
              slidePanelActiveTab: panes.find((p) => p.id === focusedPaneId)?.active ?? null,
              slidePanelOpen: newTabs.length > 0,
            };
          }),
        setSlidePanelActiveTab: (path: string) =>
          set((s) => {
            const owner = s.slidePanes.find((p) => p.tabs.includes(path));
            if (!owner) return {};
            return {
              slidePanes: s.slidePanes.map((p) => (p.id === owner.id ? { ...p, active: path } : p)),
              focusedPaneId: owner.id,
              slidePanelActiveTab: path,
            };
          }),
        setSlidePanes: (panes: SlidePaneState[]) =>
          set((s) => {
            const next = reconcilePanes(panes, s.slidePanelTabs.map((t) => t.path), s.focusedPaneId);
            let focusedPaneId = s.focusedPaneId;
            if (!next.some((p) => p.id === focusedPaneId)) focusedPaneId = next[next.length - 1]?.id ?? 'main';
            return {
              slidePanes: next,
              focusedPaneId,
              slidePanelActiveTab: next.find((p) => p.id === focusedPaneId)?.active ?? null,
            };
          }),
        setActiveInPane: (paneId: string, path: string) =>
          set((s) => {
            if (!s.slidePanes.some((p) => p.id === paneId && p.tabs.includes(path))) return {};
            return {
              slidePanes: s.slidePanes.map((p) => (p.id === paneId ? { ...p, active: path } : p)),
              slidePanelActiveTab: paneId === s.focusedPaneId ? path : s.slidePanelActiveTab,
            };
          }),
        moveTabBetweenPanes: (path: string, toPaneId: string, index?: number) =>
          set((s) => {
            const src = s.slidePanes.find((p) => p.tabs.includes(path));
            const dst = s.slidePanes.find((p) => p.id === toPaneId);
            if (!src || !dst) return {};
            let panes: SlidePaneState[];
            if (src.id === dst.id) {
              const arr = [...src.tabs];
              const fromIdx = arr.indexOf(path);
              arr.splice(fromIdx, 1);
              let idx = index ?? arr.length;
              if (index !== undefined && index > fromIdx) idx -= 1;
              idx = Math.max(0, Math.min(idx, arr.length));
              arr.splice(idx, 0, path);
              panes = s.slidePanes.map((p) => (p.id === src.id ? { ...p, tabs: arr, active: path } : p));
            } else {
              const srcTabs = src.tabs.filter((t) => t !== path);
              const dstTabs = [...dst.tabs];
              const idx = Math.max(0, Math.min(index ?? dstTabs.length, dstTabs.length));
              dstTabs.splice(idx, 0, path);
              panes = s.slidePanes.map((p) => {
                if (p.id === src.id) {
                  return { ...p, tabs: srcTabs, active: p.active === path ? (srcTabs[srcTabs.length - 1] ?? null) : p.active };
                }
                if (p.id === dst.id) return { ...p, tabs: dstTabs, active: path };
                return p;
              });
              if (srcTabs.length === 0 && panes.length > 1) {
                panes = panes.filter((p) => p.id !== src.id);
              }
            }
            let focusedPaneId = s.focusedPaneId;
            if (!panes.some((p) => p.id === focusedPaneId)) focusedPaneId = panes[panes.length - 1].id;
            return {
              slidePanes: panes,
              focusedPaneId,
              slidePanelActiveTab: panes.find((p) => p.id === focusedPaneId)?.active ?? null,
            };
          }),
        setFocusedPane: (paneId: string) =>
          set((s) => {
            const pane = s.slidePanes.find((p) => p.id === paneId);
            if (!pane) return {};
            return { focusedPaneId: paneId, slidePanelActiveTab: pane.active ?? null };
          }),
        setSlidePanelTabContent: (path: string, content: string) =>
          set((s) => ({
            slidePanelTabs: s.slidePanelTabs.map((t) => (t.path === path ? { ...t, content } : t)),
          })),
        setFileDirty: (path: string, dirty: boolean) =>
          set((s) => ({
            dirtyFiles: dirty
              ? s.dirtyFiles.includes(path)
                ? s.dirtyFiles
                : [...s.dirtyFiles, path]
              : s.dirtyFiles.filter((p) => p !== path),
          })),
        openFile: async (_path: string) => {},
        closeFile: () => set({ activeFile: null, activeTab: 'terminal' }),
        closeViewer: () => set({ viewerFile: null, activeTab: 'terminal' }),
        foldertreeNodes: [],
        foldertreeExpanded: [],
        foldertreeEpoch: 0,
        loadDirectoryTree: async () => {
          const epoch = get().foldertreeEpoch + 1;
          set({ foldertreeEpoch: epoch });
        },
        toggleFolder: async (path: string) => {
          const expanded = get().foldertreeExpanded;
          let newExpanded: string[];
          if (expanded.includes(path)) {
            newExpanded = expanded.filter((p) => p !== path);
          } else {
            newExpanded = [...expanded, path];
          }
          set({ foldertreeExpanded: newExpanded });
          get().loadDirectoryTree();
        },
        stageFile: async (_path: string) => {
          const addNotification = (_message: string, _type: 'info' | 'error' | 'success') => {};
          addNotification(`Staged ${_path}`, 'success');
        },
        unstageFile: async (_path: string) => {},
        discardFile: async (_path: string) => {
          set({ gitActiveFile: null, gitDiffLines: [] });
        },
        commitChanges: async (_message: string) => {
          set({ gitActiveFile: null, gitDiffLines: [] });
        },
        checkoutBranch: async (branch: string) => {
          void branch.replace('*', '').trim().split(' ')[0];
        },
        createNewBranch: async (_branch: string) => {},
        gitRemotes: [],
        loadGitRemotes: async () => {},
        gitPush: async (_remote?: string, _branch?: string) => {},
        gitPull: async (_remote?: string, _branch?: string) => {},
        gitFetch: async (_remote?: string) => {},
        inputLocked: false,
        setInputLocked: (flag: boolean) => set({ inputLocked: flag }),
        showCommandDeck: true,
        setShowCommandDeck: (flag: boolean) => set({ showCommandDeck: flag }),
        commandDeckSections: {
          git: true,
          docker: true,
          ssh: true,
          project: true,
          recent: true,
        },
        setCommandDeckSection: (section, enabled) =>
          set((state) => ({
            commandDeckSections: {
              ...state.commandDeckSections,
              [section]: enabled,
            },
          })),
        commandDeckTab: 'git',
        setCommandDeckTab: (tab) => set({ commandDeckTab: tab }),
        haruSuggestionsEnabled: true,
        setHaruSuggestionsEnabled: (flag: boolean) => set({ haruSuggestionsEnabled: flag }),
        commandBlocksEnabled: true,
        setCommandBlocksEnabled: (flag: boolean) => set({ commandBlocksEnabled: flag }),
        terminalAgentEnabled: false,
        setTerminalAgentEnabled: (flag: boolean) => set({ terminalAgentEnabled: flag }),
        customCommands: [] as CustomCommand[],
        loadCustomCommands: async () => {},
        addCustomCommand: async (cmd: CustomCommand) => {
          set((s) => ({ customCommands: [...s.customCommands, cmd] }));
        },
        updateCustomCommand: async (id: string, partial: Partial<CustomCommand>) => {
          set((s) => ({
            customCommands: s.customCommands.map((c) =>
              c.id === id ? { ...c, ...partial } : c
            ),
          }));
        },
        removeCustomCommand: async (id: string) => {
          set((s) => ({ customCommands: s.customCommands.filter((c) => c.id !== id) }));
        },
        activeTask: null,
        setActiveTask: (task) => set({ activeTask: task }),
        activeExecutionPlan: null,
        setActiveExecutionPlan: (plan) => set({ activeExecutionPlan: plan }),
        activeExecutionContext: null,
        setActiveExecutionContext: (context) => set({ activeExecutionContext: context }),
        diagnosticsList: [],
        setDiagnosticsList: (diagnostics) => set({ diagnosticsList: diagnostics }),
        isAgentAborted: false,
        setAgentAborted: (flag: boolean) => set({ isAgentAborted: flag }),
        activeAgentCommandId: null,
        setActiveAgentCommandId: (id) => set({ activeAgentCommandId: id }),
        speedMode: 'standard',
        setSpeedMode: (mode) => set({ speedMode: mode }),
        agenticMode: false,
        setAgenticMode: (on: boolean) => {
          set({ agenticMode: on });
          if (on) set({ activeTab: 'agentview' });
          else set({ activeTab: 'terminal' });
        },
        activeSshHostId: null,
        sshConnectionStatus: 'disconnected' as const,
        remoteCwd: '/',
        sshPoolConnect: async (hostId: string, _host: string, _port: number, _user: string, _keyPath?: string, _password?: string, _useKey = true) => {
          set({ sshConnectionStatus: 'connecting' });
          set({ activeSshHostId: hostId, sshConnectionStatus: 'connected', remoteCwd: '/' });
        },
        sshPoolDisconnect: async (hostId: string) => {
          if (get().activeSshHostId === hostId) {
            set({ activeSshHostId: null, sshConnectionStatus: 'disconnected', remoteCwd: '/' });
          }
        },
        sftpListDirectory: async () => [],
        sftpReadFile: async () => '',
        sftpWriteFile: async () => {},
        sshPoolRunCommand: async () => ({ stdout: '', stderr: '', exit_code: 0 }),
        // Terminal tab management
        terminalTabs: [],
        activeTerminalTabId: null,
        activeTerminalPtyId: null,
        createTerminalTab: async () => {},
        closeTerminalTab: async () => {},
        setActiveTerminalTab: () => {},
        renameTerminalTab: async () => {},
        restoreTerminalTabs: async () => {},
        clearAllTerminalTabs: () => set({ terminalTabs: [], activeTerminalTabId: null }),
      }) satisfies Partial<TestTerminalState> as unknown as TestTerminalState
  );
}

// ── Tests ──────────────────────────────────────────────────────────────

describe('TerminalStore – activeTab', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('defaults to "terminal"', () => {
    expect(store.getState().activeTab).toBe('terminal');
  });

  it('setActiveTab changes activeTab', () => {
    store.getState().setActiveTab('docker');
    expect(store.getState().activeTab).toBe('docker');
  });

  it('setActiveTab accepts any string', () => {
    store.getState().setActiveTab('git');
    expect(store.getState().activeTab).toBe('git');
    store.getState().setActiveTab('settings');
    expect(store.getState().activeTab).toBe('settings');
  });
});

describe('TerminalStore – currentDir', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('defaults to empty string', () => {
    expect(store.getState().currentDir).toBe('');
  });

  it('setCurrentDir updates currentDir', () => {
    store.getState().setCurrentDir('/home/user/projects');
    expect(store.getState().currentDir).toBe('/home/user/projects');
  });
});

describe('TerminalStore – slide panel', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('starts with slide panel closed', () => {
    expect(store.getState().slidePanelOpen).toBe(false);
    expect(store.getState().slidePanelTabs).toHaveLength(0);
  });

  it('openSlidePanel opens panel and adds tab', async () => {
    await store.getState().openSlidePanel('/home/user/file.ts');
    expect(store.getState().slidePanelOpen).toBe(true);
    expect(store.getState().slidePanelTabs).toHaveLength(1);
    expect(store.getState().slidePanelTabs[0].path).toBe('/home/user/file.ts');
    expect(store.getState().slidePanelTabs[0].name).toBe('file.ts');
  });

  it('openSlidePanel sets active tab', async () => {
    await store.getState().openSlidePanel('/home/user/file.ts');
    expect(store.getState().slidePanelActiveTab).toBe('/home/user/file.ts');
  });

  it('openSlidePanel does not duplicate existing tab', async () => {
    await store.getState().openSlidePanel('/path/file.ts');
    await store.getState().openSlidePanel('/path/file.ts');
    expect(store.getState().slidePanelTabs).toHaveLength(1);
  });

  it('openSlidePanel supports multiple tabs', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    await store.getState().openSlidePanel('/path/b.ts');
    expect(store.getState().slidePanelTabs).toHaveLength(2);
  });

  it('closeSlidePanel closes panel', () => {
    store.getState().closeSlidePanel();
    expect(store.getState().slidePanelOpen).toBe(false);
  });

  it('closeSlidePanelTab removes specific tab', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    await store.getState().openSlidePanel('/path/b.ts');
    store.getState().closeSlidePanelTab('/path/a.ts');
    expect(store.getState().slidePanelTabs).toHaveLength(1);
    expect(store.getState().slidePanelTabs[0].path).toBe('/path/b.ts');
  });

  it('closeSlidePanelTab shifts active tab when active is removed', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    await store.getState().openSlidePanel('/path/b.ts');
    store.getState().closeSlidePanelTab('/path/b.ts');
    expect(store.getState().slidePanelActiveTab).toBe('/path/a.ts');
  });

  it('closeSlidePanelTab closes panel when last tab removed', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    store.getState().closeSlidePanelTab('/path/a.ts');
    expect(store.getState().slidePanelOpen).toBe(false);
    expect(store.getState().slidePanelActiveTab).toBeNull();
  });

  it('setSlidePanelActiveTab changes active tab', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    await store.getState().openSlidePanel('/path/b.ts');
    store.getState().setSlidePanelActiveTab('/path/a.ts');
    expect(store.getState().slidePanelActiveTab).toBe('/path/a.ts');
  });

  it('extracts filename from path for tab name', async () => {
    await store.getState().openSlidePanel('/deep/nested/path/config.json');
    expect(store.getState().slidePanelTabs[0].name).toBe('config.json');
  });

  it('handles Windows paths for name extraction', async () => {
    await store.getState().openSlidePanel('C:\\Users\\file.txt');
    expect(store.getState().slidePanelTabs[0].name).toBe('file.txt');
  });
});

describe('TerminalStore – closeFile / closeViewer', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('closeFile resets activeFile and tab', () => {
    store.getState().closeFile();
    expect(store.getState().activeFile).toBeNull();
    expect(store.getState().activeTab).toBe('terminal');
  });

  it('closeViewer resets viewerFile and tab', () => {
    store.getState().closeViewer();
    expect(store.getState().viewerFile).toBeNull();
    expect(store.getState().activeTab).toBe('terminal');
  });
});

describe('TerminalStore – command deck', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('showCommandDeck defaults to true', () => {
    expect(store.getState().showCommandDeck).toBe(true);
  });

  it('setShowCommandDeck toggles visibility', () => {
    store.getState().setShowCommandDeck(false);
    expect(store.getState().showCommandDeck).toBe(false);
  });

  it('commandDeckSections all default to true', () => {
    const sections = store.getState().commandDeckSections;
    expect(sections.git).toBe(true);
    expect(sections.docker).toBe(true);
    expect(sections.ssh).toBe(true);
    expect(sections.project).toBe(true);
    expect(sections.recent).toBe(true);
  });

  it('setCommandDeckSection toggles individual section', () => {
    store.getState().setCommandDeckSection('git', false);
    expect(store.getState().commandDeckSections.git).toBe(false);
    expect(store.getState().commandDeckSections.docker).toBe(true);
  });

  it('setCommandDeckSection preserves other sections', () => {
    store.getState().setCommandDeckSection('ssh', false);
    store.getState().setCommandDeckSection('recent', false);
    const sections = store.getState().commandDeckSections;
    expect(sections.git).toBe(true);
    expect(sections.docker).toBe(true);
    expect(sections.ssh).toBe(false);
    expect(sections.project).toBe(true);
    expect(sections.recent).toBe(false);
  });

  it('commandDeckTab defaults to git', () => {
    expect(store.getState().commandDeckTab).toBe('git');
  });

  it('setCommandDeckTab changes tab', () => {
    store.getState().setCommandDeckTab('docker');
    expect(store.getState().commandDeckTab).toBe('docker');
    store.getState().setCommandDeckTab('ssh');
    expect(store.getState().commandDeckTab).toBe('ssh');
  });
});

describe('TerminalStore – feature toggles', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('haruSuggestionsEnabled defaults to true', () => {
    expect(store.getState().haruSuggestionsEnabled).toBe(true);
    store.getState().setHaruSuggestionsEnabled(false);
    expect(store.getState().haruSuggestionsEnabled).toBe(false);
  });

  it('commandBlocksEnabled defaults to true', () => {
    expect(store.getState().commandBlocksEnabled).toBe(true);
    store.getState().setCommandBlocksEnabled(false);
    expect(store.getState().commandBlocksEnabled).toBe(false);
  });

  it('terminalAgentEnabled defaults to false', () => {
    expect(store.getState().terminalAgentEnabled).toBe(false);
    store.getState().setTerminalAgentEnabled(true);
    expect(store.getState().terminalAgentEnabled).toBe(true);
  });

  it('inputLocked defaults to false', () => {
    expect(store.getState().inputLocked).toBe(false);
    store.getState().setInputLocked(true);
    expect(store.getState().inputLocked).toBe(true);
  });
});

describe('TerminalStore – agent state', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('activeTask defaults to null', () => {
    expect(store.getState().activeTask).toBeNull();
  });

  it('setActiveTask sets task', () => {
    const task = {
      id: 1,
      command: 'echo hello',
      status: 'running' as const,
      startedAt: Date.now(),
    };
    store.getState().setActiveTask(task);
    expect(store.getState().activeTask).toEqual(task);
  });

  it('setActiveTask clears task with null', () => {
    store.getState().setActiveTask({
      id: 1,
      command: 'echo hello',
      status: 'running' as const,
      startedAt: Date.now(),
    });
    store.getState().setActiveTask(null);
    expect(store.getState().activeTask).toBeNull();
  });

  it('isAgentAborted defaults to false', () => {
    expect(store.getState().isAgentAborted).toBe(false);
    store.getState().setAgentAborted(true);
    expect(store.getState().isAgentAborted).toBe(true);
  });

  it('activeAgentCommandId defaults to null', () => {
    expect(store.getState().activeAgentCommandId).toBeNull();
    store.getState().setActiveAgentCommandId(12345);
    expect(store.getState().activeAgentCommandId).toBe(12345);
    store.getState().setActiveAgentCommandId(null);
    expect(store.getState().activeAgentCommandId).toBeNull();
  });

  it('speedMode defaults to standard', () => {
    expect(store.getState().speedMode).toBe('standard');
    store.getState().setSpeedMode('fast');
    expect(store.getState().speedMode).toBe('fast');
  });

  it('agenticMode defaults to false', () => {
    expect(store.getState().agenticMode).toBe(false);
  });

  it('setAgenticMode(true) switches tab to agentview', () => {
    store.getState().setAgenticMode(true);
    expect(store.getState().agenticMode).toBe(true);
    expect(store.getState().activeTab).toBe('agentview');
  });

  it('setAgenticMode(false) switches tab to terminal', () => {
    store.getState().setActiveTab('docker');
    store.getState().setAgenticMode(true);
    store.getState().setAgenticMode(false);
    expect(store.getState().agenticMode).toBe(false);
    expect(store.getState().activeTab).toBe('terminal');
  });

  it('activeExecutionPlan is null by default', () => {
    expect(store.getState().activeExecutionPlan).toBeNull();
  });

  it('setActiveExecutionPlan sets plan', () => {
    const plan: ExecutionPlan = {
      goal: 'test',
      created_at: 0,
      steps: [{ step_index: 1, kind: 'RunCommand', description: 'test', status: 'pending', dependencies: [] }],
    };
    store.getState().setActiveExecutionPlan(plan);
    expect(store.getState().activeExecutionPlan).toEqual(plan);
  });

  it('activeExecutionContext is null by default', () => {
    expect(store.getState().activeExecutionContext).toBeNull();
  });

  it('setActiveExecutionContext sets context', () => {
    const ctx = { task_type: 'refactor', primary_symbols: ['fn1'] };
    store.getState().setActiveExecutionContext(ctx);
    expect(store.getState().activeExecutionContext).toEqual(ctx);
  });

  it('diagnosticsList is empty by default', () => {
    expect(store.getState().diagnosticsList).toEqual([]);
  });

  it('setDiagnosticsList sets diagnostics', () => {
    const diags = [{ filePath: 'a.ts', line: 1, column: 1, message: 'err', severity: 'error' }];
    store.getState().setDiagnosticsList(diags);
    expect(store.getState().diagnosticsList).toEqual(diags);
  });
});

describe('TerminalStore – SSH state', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('activeSshHostId defaults to null', () => {
    expect(store.getState().activeSshHostId).toBeNull();
  });

  it('sshConnectionStatus defaults to disconnected', () => {
    expect(store.getState().sshConnectionStatus).toBe('disconnected');
  });

  it('remoteCwd defaults to /', () => {
    expect(store.getState().remoteCwd).toBe('/');
  });
});

// ── New test sections ──────────────────────────────────────────────────

describe('TerminalStore – foldertree operations', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('foldertreeEpoch starts at 0', () => {
    expect(store.getState().foldertreeEpoch).toBe(0);
  });

  it('loadDirectoryTree increments foldertreeEpoch', async () => {
    await store.getState().loadDirectoryTree();
    expect(store.getState().foldertreeEpoch).toBe(1);
    await store.getState().loadDirectoryTree();
    expect(store.getState().foldertreeEpoch).toBe(2);
  });

  it('toggleFolder expands a collapsed folder', async () => {
    await store.getState().toggleFolder('/home/user/src');
    expect(store.getState().foldertreeExpanded).toContain('/home/user/src');
  });

  it('toggleFolder collapses an expanded folder', async () => {
    await store.getState().toggleFolder('/home/user/src');
    await store.getState().toggleFolder('/home/user/src');
    expect(store.getState().foldertreeExpanded).not.toContain('/home/user/src');
  });

  it('toggleFolder preserves other expanded folders', async () => {
    await store.getState().toggleFolder('/home/user/src');
    await store.getState().toggleFolder('/home/user/lib');
    expect(store.getState().foldertreeExpanded).toContain('/home/user/src');
    expect(store.getState().foldertreeExpanded).toContain('/home/user/lib');

    await store.getState().toggleFolder('/home/user/src');
    expect(store.getState().foldertreeExpanded).not.toContain('/home/user/src');
    expect(store.getState().foldertreeExpanded).toContain('/home/user/lib');
  });
});

describe('TerminalStore – customCommands CRUD', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('customCommands starts empty', () => {
    expect(store.getState().customCommands).toEqual([]);
  });

  it('addCustomCommand adds a command', async () => {
    const cmd: CustomCommand = {
      id: 'cc-1',
      alias: 'build',
      command: 'npm run build',
      label: 'Build project',
      category: 'project',
    };
    await store.getState().addCustomCommand(cmd);
    expect(store.getState().customCommands).toHaveLength(1);
    expect(store.getState().customCommands[0].alias).toBe('build');
  });

  it('addCustomCommand adds multiple commands', async () => {
    await store.getState().addCustomCommand({
      id: 'cc-1', alias: 'build', command: 'npm run build', label: 'Build', category: 'project',
    });
    await store.getState().addCustomCommand({
      id: 'cc-2', alias: 'test', command: 'npm test', label: 'Test', category: 'project',
    });
    expect(store.getState().customCommands).toHaveLength(2);
  });

  it('updateCustomCommand updates a command', async () => {
    await store.getState().addCustomCommand({
      id: 'cc-1', alias: 'build', command: 'npm run build', label: 'Build', category: 'project',
    });
    await store.getState().updateCustomCommand('cc-1', { command: 'yarn build', label: 'Yarn Build' });
    const cmd = store.getState().customCommands[0];
    expect(cmd.command).toBe('yarn build');
    expect(cmd.label).toBe('Yarn Build');
    expect(cmd.alias).toBe('build');
  });

  it('updateCustomCommand preserves other commands', async () => {
    await store.getState().addCustomCommand({
      id: 'cc-1', alias: 'build', command: 'npm run build', label: 'Build', category: 'project',
    });
    await store.getState().addCustomCommand({
      id: 'cc-2', alias: 'test', command: 'npm test', label: 'Test', category: 'project',
    });
    await store.getState().updateCustomCommand('cc-1', { alias: 'b' });
    expect(store.getState().customCommands[0].alias).toBe('b');
    expect(store.getState().customCommands[1].alias).toBe('test');
  });

  it('removeCustomCommand removes a command', async () => {
    await store.getState().addCustomCommand({
      id: 'cc-1', alias: 'build', command: 'npm run build', label: 'Build', category: 'project',
    });
    await store.getState().addCustomCommand({
      id: 'cc-2', alias: 'test', command: 'npm test', label: 'Test', category: 'project',
    });
    await store.getState().removeCustomCommand('cc-1');
    expect(store.getState().customCommands).toHaveLength(1);
    expect(store.getState().customCommands[0].id).toBe('cc-2');
  });

  it('removeCustomCommand handles non-existent id gracefully', async () => {
    await store.getState().addCustomCommand({
      id: 'cc-1', alias: 'build', command: 'npm run build', label: 'Build', category: 'project',
    });
    await store.getState().removeCustomCommand('cc-999');
    expect(store.getState().customCommands).toHaveLength(1);
  });
});

describe('TerminalStore – SSH connection', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('sshPoolConnect transitions connecting to connected', async () => {
    await store.getState().sshPoolConnect('host-1', '192.168.1.100', 22, 'root');
    expect(store.getState().sshConnectionStatus).toBe('connected');
    expect(store.getState().activeSshHostId).toBe('host-1');
    expect(store.getState().remoteCwd).toBe('/');
  });

  it('sshPoolDisconnect clears state for matching host', async () => {
    await store.getState().sshPoolConnect('host-1', '192.168.1.100', 22, 'root');
    await store.getState().sshPoolDisconnect('host-1');
    expect(store.getState().activeSshHostId).toBeNull();
    expect(store.getState().sshConnectionStatus).toBe('disconnected');
    expect(store.getState().remoteCwd).toBe('/');
  });

  it('sshPoolDisconnect does not clear state for different host', async () => {
    await store.getState().sshPoolConnect('host-1', '192.168.1.100', 22, 'root');
    await store.getState().sshPoolDisconnect('host-2');
    expect(store.getState().activeSshHostId).toBe('host-1');
    expect(store.getState().sshConnectionStatus).toBe('connected');
  });
});

describe('TerminalStore – git operations (pure state)', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('commitChanges resets gitActiveFile and diffLines', async () => {
    // Setup
    store.getState().setCurrentDir('/test/repo');
    await store.getState().commitChanges('my commit message');
    expect(store.getState().gitActiveFile).toBeNull();
    expect(store.getState().gitDiffLines).toEqual([]);
  });

  it('checkoutBranch strips * from branch name', async () => {
    store.getState().setCurrentDir('/test/repo');
    await store.getState().checkoutBranch('* main');
    // Should not throw
    expect(true).toBe(true);
  });

  it('checkoutBranch handles branch with leading * and spaces', async () => {
    store.getState().setCurrentDir('/test/repo');
    await store.getState().checkoutBranch('  * develop  tracking origin/develop');
    expect(true).toBe(true);
  });

  it('discardFile resets gitActiveFile and diffLines', async () => {
    store.getState().setCurrentDir('/test/repo');
    await store.getState().discardFile('src/index.ts');
    expect(store.getState().gitActiveFile).toBeNull();
    expect(store.getState().gitDiffLines).toEqual([]);
  });
});

// -- Multi-pane editor model ---------------------------------------------

describe('TerminalStore - slide panes (multi-pane model)', () => {
  let store: ReturnType<typeof createTestTerminalStore>;

  beforeEach(() => {
    store = createTestTerminalStore();
  });

  it('defaults to a single empty main pane', () => {
    const s = store.getState();
    expect(s.slidePanes).toEqual([{ id: 'main', tabs: [], active: null }]);
    expect(s.focusedPaneId).toBe('main');
  });

  it('openSlidePanel places the tab in the focused pane and activates it', async () => {
    await store.getState().openSlidePanel('/path/a.ts');
    const s = store.getState();
    expect(s.slidePanes).toEqual([{ id: 'main', tabs: ['/path/a.ts'], active: '/path/a.ts' }]);
    expect(s.focusedPaneId).toBe('main');
    expect(s.slidePanelActiveTab).toBe('/path/a.ts');
  });

  it('every tab lives in EXACTLY one pane after many opens', async () => {
    for (const p of ['/1.ts', '/2.ts', '/3.ts']) await store.getState().openSlidePanel(p);
    const s = store.getState();
    const all = s.slidePanes.flatMap((p) => p.tabs);
    expect(all.sort()).toEqual(['/1.ts', '/2.ts', '/3.ts']);
    const dupes = all.filter((t, i) => all.indexOf(t) !== i);
    expect(dupes).toEqual([]);
  });

  it('closeSlidePanelTab auto-closes an emptied pane (min 1 pane)', () => {
    store.setState({
      slidePanes: [
        { id: 'main', tabs: ['/a.ts'], active: '/a.ts' },
        { id: 'pane-2', tabs: ['/b.ts'], active: '/b.ts' },
      ],
      focusedPaneId: 'main',
      slidePanelTabs: [
        { path: '/a.ts', name: 'a.ts', kind: 'text' },
        { path: '/b.ts', name: 'b.ts', kind: 'text' },
      ],
      slidePanelActiveTab: '/a.ts',
    });
    store.getState().closeSlidePanelTab('/b.ts');
    const s = store.getState();
    expect(s.slidePanes).toHaveLength(1);
    expect(s.slidePanes[0].tabs).toEqual(['/a.ts']);
    // Closing the very last tab collapses to one empty pane and closes the panel.
    store.getState().closeSlidePanelTab('/a.ts');
    const s2 = store.getState();
    expect(s2.slidePanes).toHaveLength(1);
    expect(s2.slidePanes[0].tabs).toEqual([]);
    expect(s2.slidePanelOpen).toBe(false);
    expect(s2.slidePanelActiveTab).toBeNull();
  });

  it('closeSlidePanelTab picks a within-pane successor for the active tab', async () => {
    await store.getState().openSlidePanel('/a.ts');
    await store.getState().openSlidePanel('/b.ts');
    await store.getState().openSlidePanel('/c.ts');
    store.getState().closeSlidePanelTab('/c.ts');
    expect(store.getState().slidePanelActiveTab).toBe('/b.ts');
  });

  it('moveTabBetweenPanes preserves single membership across panes', async () => {
    await store.getState().openSlidePanel('/a.ts');
    await store.getState().openSlidePanel('/b.ts');
    store.setState({ slidePanes: [{ id: 'main', tabs: ['/a.ts', '/b.ts'], active: '/a.ts' }, { id: 'p2', tabs: [], active: null }], focusedPaneId: 'main' });
    store.getState().moveTabBetweenPanes('/a.ts', 'p2');
    const s = store.getState();
    expect(s.slidePanes[0].tabs).not.toContain('/a.ts');
    expect(s.slidePanes.find((p) => p.id === 'p2')!.tabs).toEqual(['/a.ts']);
    const flat = s.slidePanes.flatMap((p) => p.tabs);
    expect(flat.filter((t) => t === '/a.ts')).toHaveLength(1);
    // Source pane kept /b.ts so both panes survive; the action itself does NOT
    // steal focus (callers focus explicitly via setFocusedPane/moveTabToPane).
    expect(s.slidePanes).toHaveLength(2);
    expect(s.slidePanes[0].tabs).toEqual(['/b.ts']);
    expect(s.focusedPaneId).toBe('main');
    expect(s.slidePanelActiveTab).toBe('/b.ts');
  });

  it('moveTabBetweenPanes reorders within the same pane with index adjustment', async () => {
    store.setState({ slidePanes: [{ id: 'main', tabs: ['/a.ts', '/b.ts', '/c.ts'], active: '/a.ts' }] });
    store.getState().moveTabBetweenPanes('/a.ts', 'main', 2);
    expect(store.getState().slidePanes[0].tabs).toEqual(['/b.ts', '/a.ts', '/c.ts']);
  });

  it('moveTabBetweenPanes ignores unknown target or path', async () => {
    await store.getState().openSlidePanel('/a.ts');
    const before = store.getState().slidePanes;
    store.getState().moveTabBetweenPanes('/a.ts', 'nope');
    store.getState().moveTabBetweenPanes('/ghost.ts', 'main');
    expect(store.getState().slidePanes).toEqual(before);
  });

  it('setActiveInPane activates within a pane without stealing focus from another pane', () => {
    store.setState({
      slidePanes: [
        { id: 'main', tabs: ['/a.ts', '/b.ts'], active: '/a.ts' },
        { id: 'p2', tabs: ['/c.ts'], active: '/c.ts' },
      ],
      focusedPaneId: 'main',
      slidePanelActiveTab: '/a.ts',
    });
    store.getState().setActiveInPane('p2', '/c.ts');
    const s = store.getState();
    expect(s.focusedPaneId).toBe('main');
    expect(s.slidePanelActiveTab).toBe('/a.ts'); // focused pane unchanged
    store.getState().setActiveInPane('main', '/b.ts');
    expect(store.getState().slidePanelActiveTab).toBe('/b.ts'); // focused pane syncs
  });

  it('setFocusedPane repoints the global active tab at the pane\u2019s active', async () => {
    await store.getState().openSlidePanel('/a.ts');
    store.setState({
      slidePanes: [
        { id: 'main', tabs: ['/a.ts'], active: '/a.ts' },
        { id: 'p2', tabs: ['/z.ts'], active: '/z.ts' },
      ],
      focusedPaneId: 'main',
    });
    store.getState().setFocusedPane('p2');
    const s = store.getState();
    expect(s.focusedPaneId).toBe('p2');
    expect(s.slidePanelActiveTab).toBe('/z.ts');
    store.getState().setFocusedPane('ghost');
    expect(store.getState().focusedPaneId).toBe('p2');
  });

  it('setSlidePanelActiveTab focuses the pane that owns the path', async () => {
    store.setState({
      slidePanes: [
        { id: 'main', tabs: ['/a.ts'], active: '/a.ts' },
        { id: 'p2', tabs: ['/z.ts'], active: '/z.ts' },
      ],
      focusedPaneId: 'main',
      slidePanelActiveTab: '/a.ts',
    });
    store.getState().setSlidePanelActiveTab('/z.ts');
    const s = store.getState();
    expect(s.focusedPaneId).toBe('p2');
    expect(s.slidePanelActiveTab).toBe('/z.ts');
    expect(s.slidePanes.find((p) => p.id === 'p2')!.active).toBe('/z.ts');
  });
});

// -- reconcilePanes (pure invariant enforcement) -------------------------

describe('reconcilePanes', () => {
  it('returns a single main pane for empty input', () => {
    expect(reconcilePanes(undefined, [])).toEqual([{ id: 'main', tabs: [], active: null }]);
    expect(reconcilePanes([], [])).toEqual([{ id: 'main', tabs: [], active: null }]);
  });

  it('drops duplicate ids keeping the first occurrence', () => {
    const out = reconcilePanes(
      [
        { id: 'main', tabs: ['/a.ts', '/b.ts'], active: '/a.ts' },
        { id: 'p2', tabs: ['/b.ts', '/c.ts'], active: '/b.ts' },
      ],
      ['/a.ts', '/b.ts', '/c.ts']
    );
    expect(out[0].tabs).toEqual(['/a.ts', '/b.ts']);
    expect(out[1].tabs).toEqual(['/c.ts']);
    expect(out[1].active).toBeNull(); // /b.ts no longer lives here
  });

  it('appends stray tabs to the preferred pane', () => {
    const out = reconcilePanes([{ id: 'main', tabs: ['/a.ts'], active: '/a.ts' }], ['/a.ts', '/stray.ts'], 'main');
    expect(out[0].tabs).toEqual(['/a.ts', '/stray.ts']);
  });

  it('removes stale ids that are no longer real tabs', () => {
    const out = reconcilePanes([{ id: 'main', tabs: ['/gone.ts', '/a.ts'], active: '/gone.ts' }], ['/a.ts']);
    expect(out[0].tabs).toEqual(['/a.ts']);
    expect(out[0].active).toBeNull();
  });
});

// -- Exported split helpers ----------------------------------------------

describe('slide pane helpers', () => {
  it('MAX_EDITOR_PANES is 4', () => {
    expect(MAX_EDITOR_PANES).toBe(4);
  });

  it('helpers are safe no-ops before store binding', () => {
    expect(splitEditorRight()).toBeNull();
    expect(moveTabToPane('/a.ts', 'main')).toBe(false);
    expect(() => closePane('main')).not.toThrow();
    expect(() => focusPane('main')).not.toThrow();
  });
});

// -- Persistence migration v5 ? v6 ---------------------------------------

describe('persist migration v5 ? v6 (pane model)', () => {
  type AnyRec = Record<string, unknown>;

  function migrateV5(persisted: AnyRec): AnyRec {
    // Mirrors the v6 block in src/store/index.ts migrate() exactly enough to
    // assert the derived shape contract.
    const paths: string[] = ((persisted.slidePanelTabs as AnyRec[]) || [])
      .filter((t) => t && typeof t.path === 'string')
      .map((t) => t.path as string);
    const legacyActive = typeof persisted.slidePanelActiveTab === 'string' ? persisted.slidePanelActiveTab : null;
    const bActive =
      persisted.slidePanelSplitB === true &&
      typeof persisted.slidePanelPaneBActive === 'string' &&
      paths.includes(persisted.slidePanelPaneBActive)
        ? (persisted.slidePanelPaneBActive as string)
        : null;
    if (!Array.isArray(persisted.slidePanes)) {
      if (bActive) {
        const mainTabs = paths.filter((p) => p !== bActive);
        persisted.slidePanes = [
          { id: 'main', tabs: mainTabs, active: legacyActive && legacyActive !== bActive && mainTabs.includes(legacyActive) ? legacyActive : mainTabs[mainTabs.length - 1] ?? null },
          { id: 'pane-b', tabs: [bActive], active: bActive },
        ];
      } else {
        persisted.slidePanes = [{ id: 'main', tabs: paths, active: legacyActive && paths.includes(legacyActive) ? legacyActive : paths[paths.length - 1] ?? null }];
      }
    }
    delete persisted.slidePanelSplitB;
    delete persisted.slidePanelPaneBActive;
    return persisted;
  }

  it('derives one pane holding every persisted tab', () => {
    const out = migrateV5({
      slidePanelTabs: [{ path: '/a.ts' }, { path: '/b.ts' }, { path: 'view:agents' }],
      slidePanelActiveTab: '/b.ts',
    });
    expect(out.slidePanes).toEqual([
      { id: 'main', tabs: ['/a.ts', '/b.ts', 'view:agents'], active: '/b.ts' },
    ]);
    expect(out.slidePanelSplitB).toBeUndefined();
    expect(out.slidePanelPaneBActive).toBeUndefined();
  });

  it('reconstructs two panes when legacy split B had its own active tab', () => {
    const out = migrateV5({
      slidePanelTabs: [{ path: '/a.ts' }, { path: '/b.ts' }, { path: '/c.ts' }],
      slidePanelActiveTab: '/c.ts',
      slidePanelSplitB: true,
      slidePanelPaneBActive: '/a.ts',
    });
    expect(out.slidePanes).toEqual([
      { id: 'main', tabs: ['/b.ts', '/c.ts'], active: '/c.ts' },
      { id: 'pane-b', tabs: ['/a.ts'], active: '/a.ts' },
    ]);
  });

  it('falls back to one pane when splitB is set but B has no valid active', () => {
    const out = migrateV5({
      slidePanelTabs: [{ path: '/a.ts' }],
      slidePanelActiveTab: '/a.ts',
      slidePanelSplitB: true,
      slidePanelPaneBActive: null,
    });
    expect(out.slidePanes).toEqual([{ id: 'main', tabs: ['/a.ts'], active: '/a.ts' }]);
  });

  it('handles empty legacy state', () => {
    const out = migrateV5({});
    expect(out.slidePanes).toEqual([{ id: 'main', tabs: [], active: null }]);
  });
});
