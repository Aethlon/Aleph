// Code bookmarks. Kept out of the main persisted app slice because a bookmark
// list is project data, not window chrome: it has its own storage key and can
// be cleared without touching themes, tabs or terminal state.
import { create } from 'zustand';
import { persist } from 'zustand/middleware';

export interface BookmarkState {
  /** Normalized path -> sorted 1-based line numbers. */
  bookmarks: Record<string, number[]>;
  toggle: (path: string, line: number) => void;
  remove: (path: string, line: number) => void;
  clearPath: (path: string) => void;
  clearUnderPath: (path: string) => void;
  moveUnderPath: (oldPath: string, newPath: string) => void;
  clearAll: () => void;
}

export function normalizeBookmarkPath(path: string): string {
  return path.replace(/\\/g, '/');
}

export function bookmarkLinesFor(bookmarks: Record<string, number[]>, path: string): number[] {
  return bookmarks[normalizeBookmarkPath(path)] ?? [];
}

export const useBookmarkStore = create<BookmarkState>()(
  persist(
    (set) => ({
      bookmarks: {},
      toggle: (path, line) => set((s) => {
        const key = normalizeBookmarkPath(path);
        if (line < 1) return {};
        const current = s.bookmarks[key] ?? [];
        const next = current.includes(line)
          ? current.filter((l) => l !== line)
          : [...current, line].sort((a, b) => a - b);
        const bookmarks = { ...s.bookmarks };
        if (next.length === 0) delete bookmarks[key];
        else bookmarks[key] = next;
        return { bookmarks };
      }),
      remove: (path, line) => set((s) => {
        const key = normalizeBookmarkPath(path);
        const current = s.bookmarks[key] ?? [];
        const next = current.filter((l) => l !== line);
        const bookmarks = { ...s.bookmarks };
        if (next.length === 0) delete bookmarks[key];
        else bookmarks[key] = next;
        return { bookmarks };
      }),
      clearPath: (path) => set((s) => {
        const key = normalizeBookmarkPath(path);
        if (!(key in s.bookmarks)) return {};
        const bookmarks = { ...s.bookmarks };
        delete bookmarks[key];
        return { bookmarks };
      }),
      clearUnderPath: (path) => set((s) => {
        const root = normalizeBookmarkPath(path).replace(/\/+$/, '').toLowerCase();
        const bookmarks = { ...s.bookmarks };
        let changed = false;
        for (const key of Object.keys(bookmarks)) {
          const k = key.toLowerCase();
          if (k === root || k.startsWith(`${root}/`)) {
            delete bookmarks[key];
            changed = true;
          }
        }
        return changed ? { bookmarks } : {};
      }),
      moveUnderPath: (oldPath, newPath) => set((s) => {
        const oldRoot = normalizeBookmarkPath(oldPath).replace(/\/+$/, '');
        const newRoot = normalizeBookmarkPath(newPath).replace(/\/+$/, '');
        const oldLower = oldRoot.toLowerCase();
        const bookmarks = { ...s.bookmarks };
        let changed = false;
        for (const [key, lines] of Object.entries(bookmarks)) {
          const k = key.toLowerCase();
          const suffix = k === oldLower
            ? ''
            : k.startsWith(`${oldLower}/`) ? key.slice(oldRoot.length) : null;
          if (suffix === null) continue;
          const target = `${newRoot}${suffix}`;
          bookmarks[target] = [...new Set([...(bookmarks[target] ?? []), ...lines])].sort((a, b) => a - b);
          delete bookmarks[key];
          changed = true;
        }
        return changed ? { bookmarks } : {};
      }),
      clearAll: () => set({ bookmarks: {} }),
    }),
    { name: 'haru-bookmarks', version: 1 },
  ),
);

/** Total number of bookmarks in the workspace. */
export function bookmarkCount(bookmarks: Record<string, number[]>): number {
  return Object.values(bookmarks).reduce((sum, lines) => sum + lines.length, 0);
}
