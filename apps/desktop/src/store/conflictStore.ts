import { create } from 'zustand';
import {
  gitConflicts,
  gitResolveConflictFile,
  gitResolveConflictRegion,
  type ConflictChoice,
  type ConflictFile,
  type ConflictReport,
  type ResolveOutcome,
} from '../lib/api/git';
import { setFileConflicts } from '../lib/editor/conflictDecorations';

/**
 * Merge conflicts, mirrored from the backend.
 *
 * The rule this store is built around: **the backend owns the list**. A conflict
 * enters `files` when `git_conflicts` reports it and leaves when a report says it
 * is gone — never because a local action finished. So a half-resolved file stays
 * in `files` with the regions still open (the backend refuses to stage it), a
 * failed resolve leaves the previous list exactly as it was, and a failed refresh
 * keeps the last known list rather than blanking it. Over-reporting a conflict is
 * the survivable error here; under-reporting one loses work.
 *
 * `resolved` is read back from git for the same reason: `ResolveOutcome.resolved`
 * is true only once the path has actually left the unmerged set.
 */
export interface ConflictState {
  /** The project these conflicts belong to. */
  dir: string;
  files: ConflictFile[];
  regionCount: number;
  loading: boolean;
  /** Last failure, as a sentence. Never clears a conflict by itself. */
  error: string | null;
  /** Path with a resolution in flight, for the row's running state. */
  busyPath: string | null;
  /** The path whose regions are expanded in the panel. */
  selectedPath: string | null;
  refresh: (dir: string) => Promise<void>;
  resolveRegion: (path: string, region: number, choice: ConflictChoice) => Promise<ResolveOutcome | null>;
  resolveFile: (path: string, side: 'ours' | 'theirs') => Promise<ResolveOutcome | null>;
  select: (path: string | null) => void;
  clear: () => void;
}

/** An empty report — what "nothing is conflicted" looks like on the wire. */
export const NO_CONFLICTS: ConflictReport = { files: [], file_count: 0, region_count: 0 };

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message || String(error);
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : String(error ?? '');
}

/**
 * Replace the list with what the backend just said, and repaint the editors.
 *
 * The decoration pass is derived from the same payload, so a file the backend
 * stopped reporting loses its bands in the same tick it loses its row. Paths that
 * are still reported keep theirs — including one whose regions shrank, which is
 * what makes a partial resolution visibly partial.
 */
function applyReport(set: (partial: Partial<ConflictState>) => void, previous: ConflictFile[], report: ConflictReport) {
  const files = Array.isArray(report?.files) ? report.files : [];
  const nextPaths = new Set(files.map((file) => file.path));
  for (const file of previous) {
    if (!nextPaths.has(file.path)) setFileConflicts(file.path, null);
  }
  for (const file of files) setFileConflicts(file.path, file.regions ?? []);
  set({
    files,
    regionCount: typeof report?.region_count === 'number' ? report.region_count : files.length,
    error: null,
  });
}

export const useConflictStore = create<ConflictState>((set, get) => ({
  dir: '',
  files: [],
  regionCount: 0,
  loading: false,
  error: null,
  busyPath: null,
  selectedPath: null,

  refresh: async (dir) => {
    if (!dir) return;
    // Captured before the reset below: these are the paths whose decorations are
    // currently painted, and they must be cleared whatever the fetch returns.
    const previous = get().files;
    const sameProject = get().dir === dir;
    set({ dir, loading: true });
    if (!sameProject) {
      // A project switch must not leave the previous project's conflicts on
      // screen, and must not leave their editors painted either.
      for (const file of previous) setFileConflicts(file.path, null);
      set({ files: [], regionCount: 0, selectedPath: null });
    }
    try {
      applyReport(set, previous, await gitConflicts(dir));
    } catch (e: unknown) {
      set({ error: errorText(e) });
    } finally {
      set({ loading: false });
    }
  },

  resolveRegion: async (path, region, choice) => {
    const { dir } = get();
    if (!dir || !path) return null;
    set({ busyPath: path, error: null });
    try {
      const outcome = await gitResolveConflictRegion(dir, path, region, choice);
      applyReport(set, get().files, outcome.report);
      // The expanded path may have just left the list; stop rendering a section
      // for a file that is no longer conflicted.
      if (!outcome.report.files.some((file) => file.path === path)) {
        set({ selectedPath: null });
      }
      return outcome;
    } catch (e: unknown) {
      // The list is left exactly as it was: a resolve that failed changed
      // nothing, so the conflict must stay on screen.
      set({ error: errorText(e) });
      return null;
    } finally {
      set({ busyPath: null });
    }
  },

  resolveFile: async (path, side) => {
    const { dir } = get();
    if (!dir || !path) return null;
    set({ busyPath: path, error: null });
    try {
      const outcome = await gitResolveConflictFile(dir, path, side);
      applyReport(set, get().files, outcome.report);
      if (!outcome.report.files.some((file) => file.path === path)) {
        set({ selectedPath: null });
      }
      return outcome;
    } catch (e: unknown) {
      set({ error: errorText(e) });
      return null;
    } finally {
      set({ busyPath: null });
    }
  },

  select: (path) => set({ selectedPath: path }),

  clear: () => {
    for (const file of useConflictStore.getState().files) setFileConflicts(file.path, null);
    set({ dir: '', files: [], regionCount: 0, selectedPath: null, error: null, busyPath: null });
  },
}));

/** The conflicted entry for `path`, if the backend still reports one. */
export function conflictFor(files: readonly ConflictFile[], path: string | null): ConflictFile | null {
  if (!path) return null;
  return files.find((file) => file.path === path) ?? null;
}