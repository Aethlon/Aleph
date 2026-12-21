import { create } from 'zustand';
import { invoke } from '../lib/transport';
import { globalEventBus } from '../lib/agent/stream/event-bus';

export interface Project {
  id: string;
  name: string;
  path: string;
  added_at: number;
  last_opened_at: number;
  trusted?: boolean;
  /**
   * Base project a worktree checkout belongs to.
   *
   * Only ephemeral worktree projects carry this. `path` stays the checkout (so
   * the editor, LSP server root and sandbox scope are unchanged), while
   * per-project preferences resolve against this base path. Not persisted: the
   * worktree project is never added to the saved project list.
   */
  policyRoot?: string;
}

export interface SearchResult {
  file_path: string;
  score: number;
  matches: Array<{
    kind: string;
    text: string;
    line: number | null;
  }>;
}

export interface FileReadResult {
  path: string;
  content: string;
  total_lines: number;
  truncated: boolean;
  size_bytes: number;
}

export interface LinesReadResult {
  path: string;
  start_line: number;
  end_line: number;
  content: string;
  total_lines: number;
}

export interface GrepMatch {
  line_number: number;
  line: string;
  path: string;
}

export interface GrepResult {
  matches: GrepMatch[];
  total_matches: number;
  truncated: boolean;
  files_searched: number;
}

export interface DirEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size_bytes: number | null;
  extension: string | null;
}

export interface FindFilesResult {
  files: string[];
  total: number;
  truncated: boolean;
}

export interface IndexerStatusDetail {
  status: string;
  current_dir: string | null;
  active_file: string | null;
  queued_files: number;
  cached_files: number;
  running: boolean;
}

export interface IndexDoneSummary {
  durationMs: number;
  filesIndexed: number;
  symbolsIndexed: number;
  dbFileCount: number;
}

interface IndexingProgressPayload {
  status?: string;
  current_file?: string | null;
  indexed_count?: number;
  total_count?: number;
}

interface IndexingDonePayload {
  duration_ms?: number;
  files_indexed?: number;
  symbols_indexed?: number;
  db_file_count?: number;
}

interface HaruState {
  projects: Project[];
  currentProject: Project | null;
  selectedProject: Project | null;
  indexingStatus: string;
  indexerDetail: IndexerStatusDetail | null;
  indexPhase: string;
  indexError: string | null;
  lastIndexSummary: IndexDoneSummary | null;
  /**
   * Project the frontend last asked to index. The backend keeps ONE indexer
   * manager and its progress/done events carry no directory, so this stamp is
   * the only thing that ties a status to a project: a surface must not report
   * a summary as project B's when no run for B was ever started.
   */
  indexProjectPath: string | null;
  indexVersion: number;
  searchResults: SearchResult[];

  loadProjects: () => Promise<void>;
  addProject: (path: string, trusted?: boolean) => Promise<Project>;
  removeProject: (id: string) => Promise<void>;
  setProjectTrusted: (id: string, trusted: boolean) => Promise<Project>;
  selectProject: (project: Project) => Promise<void>;
  updateTimestamp: (id: string) => Promise<void>;
  setCurrentProject: (project: Project | null) => void;
  setSelectedProject: (project: Project | null) => void;

  startIndexing: () => Promise<void>;
  stopIndexing: () => Promise<void>;
  refreshIndexingStatus: () => Promise<void>;
  initIndexingEvents: () => void;

  searchWorkspace: (query: string) => Promise<void>;
}

let _indexingEventsInit = false;

function unwrapEventPayload(ev: unknown): unknown {
  if (ev && typeof ev === 'object' && 'payload' in ev) {
    return (ev as { payload: unknown }).payload;
  }
  return ev;
}

export const useHaruStore = create<HaruState>((set, get) => ({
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

  loadProjects: async () => {
    try {
      const projects = await invoke<Project[]>('list_projects');
      set({ projects });
    } catch (e) {
      console.error('Failed to load projects:', e);
    }
  },

  addProject: async (path: string, trusted?: boolean) => {
    const project = await invoke<Project>('add_project', { path, trusted });
    const projects = [...get().projects, project];
    set({ projects });
    return project;
  },

  removeProject: async (id: string) => {
    await invoke('remove_project', { id });
    const projects = get().projects.filter((p) => p.id !== id);
    set({ projects });
    if (get().currentProject?.id === id) {
      set({ currentProject: null });
    }
  },

  setProjectTrusted: async (id: string, trusted: boolean) => {
    const updated = await invoke<Project>('set_project_trusted', { id, trusted });
    set((state) => ({
      projects: state.projects.map((p) => (p.id === id ? updated : p)),
      currentProject: state.currentProject?.id === id ? updated : state.currentProject,
      selectedProject: state.selectedProject?.id === id ? updated : state.selectedProject,
    }));
    return updated;
  },

  selectProject: async (project: Project) => {
    // Reset editor session before switching - clears openedPaths, stale models, agent locks
    // Lazy import keeps haruStore tree-shakeable at hub screen (before Monaco loads).
    // ADE-only builds have no editor session to reset, and this dynamic import is
    // the one seam that would otherwise ship the Monaco bundle in the ADE app.
    if (import.meta.env.MODE !== 'ade') {
      try {
        const { resetEditorSession } = await import('../lib/editor/monacoSetup');
        resetEditorSession(project.path);
      } catch {
        // Monaco not yet loaded (hub screen) - ignore
      }
    }
    set({ currentProject: project, selectedProject: null });
    await get().updateTimestamp(project.id);
    try {
      const { useStore } = await import('./index');
      useStore.getState().setCurrentDir(project.path);
    } catch (e) {
      console.error('Failed to set currentDir:', e);
    }
    await get().startIndexing();
  },

  updateTimestamp: async (id: string) => {
    try {
      await invoke('update_project_timestamp', { id });
    } catch (e) {
      console.error('Failed to update timestamp:', e);
    }
  },

  setCurrentProject: (project) => set({ currentProject: project }),

  setSelectedProject: (project) => set({ selectedProject: project }),

  startIndexing: async () => {
    const project = get().currentProject;
    if (!project) return;
    try {
      set({ indexingStatus: 'starting', indexPhase: 'Starting', indexError: null, indexProjectPath: project.path });
      await invoke('start_indexing', { dir: project.path });
      set({ indexingStatus: 'indexing' });
    } catch (e: unknown) {
      console.error('Failed to start indexing:', e);
      set({ indexingStatus: 'error', indexPhase: 'Error', indexError: String(e) });
    }
  },

  stopIndexing: async () => {
    try {
      await invoke('stop_indexing');
      set({ indexingStatus: 'stopped', indexPhase: 'Stopped' });
    } catch (e) {
      console.error('Failed to stop indexing:', e);
    }
  },

  refreshIndexingStatus: async () => {
    try {
      const status = await invoke<string>('get_indexing_status');
      const detail = await invoke<IndexerStatusDetail>('get_indexing_status_detail');
      const normalized = status === 'Active' ? 'indexing' : status === 'Idle' ? 'idle' : status;
      const currentPhase = get().indexPhase;
      const phase = status === 'Idle'
        ? 'Idle'
        : ['Scanning project', 'Building symbols', 'Updating importance', 'Building graph', 'Starting'].includes(currentPhase)
          ? currentPhase
          : 'Indexing';
      set({ indexingStatus: normalized, indexerDetail: detail, indexPhase: phase });
    } catch (e) {
      console.error('Failed to get indexing status:', e);
    }
  },

  initIndexingEvents: () => {
    if (_indexingEventsInit) return;
    _indexingEventsInit = true;

    globalEventBus.on('indexing-progress', (ev: unknown) => {
      const p = unwrapEventPayload(ev) as IndexingProgressPayload | null;
      if (!p || typeof p !== 'object') return;
      const status = typeof p.status === 'string' ? p.status : 'Idle';
      const indexedCount = Number(p.indexed_count ?? 0) || 0;
      const totalCount = Number(p.total_count ?? 0) || 0;
      const statusKey = status === 'Idle' ? 'idle' : status.startsWith('Error') ? 'error' : 'indexing';
      set({
        indexingStatus: statusKey,
        indexPhase: status,
        indexError: statusKey === 'error' ? status : null,
        indexerDetail: {
          status,
          current_dir: null,
          active_file: p.current_file ?? null,
          queued_files: Math.max(0, totalCount - indexedCount),
          cached_files: indexedCount,
          running: status !== 'Idle',
        },
      });
    });

    globalEventBus.on('indexing-error', (ev: unknown) => {
      const raw = unwrapEventPayload(ev);
      const message = typeof raw === 'string' ? raw : String(raw ?? 'Indexing failed');
      const current = get().indexerDetail;
      set({
        indexingStatus: 'error',
        indexPhase: 'Error',
        indexError: message,
        indexerDetail: current ? { ...current, status: 'Error', running: false } : null,
      });
    });

    globalEventBus.on('indexing-done', (ev: unknown) => {
      const p = unwrapEventPayload(ev) as IndexingDonePayload | null;
      set((s) => ({
        indexingStatus: 'idle',
        indexPhase: 'Idle',
        indexError: null,
        lastIndexSummary: {
          durationMs: Number(p?.duration_ms ?? 0) || 0,
          filesIndexed: Number(p?.files_indexed ?? 0) || 0,
          symbolsIndexed: Number(p?.symbols_indexed ?? 0) || 0,
          dbFileCount: Number(p?.db_file_count ?? 0) || 0,
        },
        indexVersion: s.indexVersion + 1,
      }));
    });
  },

  searchWorkspace: async (query: string) => {
    const project = get().currentProject;
    if (!project || !query.trim()) return;
    try {
      const results = await invoke<SearchResult[]>('search_workspace', {
        dir: project.path,
        query,
      });
      set({ searchResults: results });
    } catch (e) {
      console.error('Search failed:', e);
    }
  },
}));
