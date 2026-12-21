import { create } from 'zustand';
import { fsDeletePath, listDirectory, readFile, viewerKind } from '../lib/api/files';
import type { FileNode } from './types';

/**
 * Chat artifacts.
 *
 * The harness writes plans / designs / analyses as markdown under
 * `<project>/.haru/artifacts/` (see `agent/kernel.rs` and `planflow/artifacts.rs`)
 * and the assistant emits `[ARTIFACT_WIDGET:<path>]` for one it just produced.
 * `message.tsx` parses that tag out of the stream and hands the path here, so
 * the store has to be able to answer "what is at this path?" from the real
 * filesystem - it was previously a stub that always resolved to `[]`, which is
 * why the widget could never load anything.
 *
 * Every call goes through `lib/api/files.ts`, which passes the `sandboxRoot()`
 * the backend needs to keep the read inside the active project.
 *
 * Persisted per project under `haru:artifacts:<key>` so a chat reload
 * restores the list without re-listing the directory.
 */

export type ArtifactType = 'plan' | 'design' | 'analysis';

export interface Artifact {
  type: ArtifactType;
  path: string;
  title: string;
  content?: string;
  size?: number;
  createdAt?: number;
}

export type ArtifactLoadState = 'idle' | 'loading' | 'ready' | 'error';

interface ArtifactState {
  artifacts: Artifact[];
  projectKey: string | null;
  status: ArtifactLoadState;
  error: string | null;
  previewArtifact: Artifact | null;
  previewContent: string | null;
  previewLoading: boolean;
  loadArtifacts: (dir: string) => Promise<void>;
  openArtifact: (artifact: Artifact) => void;
  deleteArtifact: (artifact: Artifact) => Promise<void>;
  closeArtifact: () => void;
  clearError: () => void;
}

const STORAGE_PREFIX = 'haru:artifacts:';
const ARTIFACT_DIR = '.haru/artifacts';
const PREVIEW_LIMIT = 400_000;

/** Artifacts live under `.haru/artifacts/`, falling back to `.haru/` itself. */
function joinPath(dir: string, rel: string): string {
  const sep = dir.includes('\\') ? '\\' : '/';
  return `${dir.replace(/[\\/]+$/, '')}${sep}${rel.replace(/[\\/]+/g, sep)}`;
}

/** Canonical identity of a project root: forward slashes, no trailing slash. */
function projectKeyFor(dir: string): string {
  return dir.replace(/\\/g, '/').replace(/[\\/]+$/, '');
}

function storageKey(key: string): string {
  return `${STORAGE_PREFIX}${key.toLowerCase()}`;
}

function isArtifactFile(name: string): boolean {
  return /\.(md|markdown|txt)$/i.test(name) && !name.startsWith('.');
}

/** `plan-refactor-1712.md` ? `refactor`, tagged `plan`. */
function inferType(name: string): ArtifactType {
  const base = name.replace(/\.[^.]+$/, '').toLowerCase();
  if (/\b(design|architecture|adr|spec|rfc)\b/.test(base)) return 'design';
  if (/\b(analysis|research|audit|report|findings)\b/.test(base)) return 'analysis';
  return 'plan';
}

function titleFromName(name: string): string {
  return name
    .replace(/\.[^.]+$/, '')
    .replace(/[-_]\d{6,}$/, '')
    .replace(/[-_]+/g, ' ')
    .trim() || name;
}

function readPersisted(key: string): Artifact[] {
  if (typeof localStorage === 'undefined') return [];
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (a): a is Artifact =>
        !!a && typeof a.path === 'string' && typeof a.title === 'string' && typeof a.type === 'string',
    );
  } catch {
    return [];
  }
}

function writePersisted(key: string, artifacts: Artifact[]): void {
  if (typeof localStorage === 'undefined') return;
  try {
    // Content is dropped: it is refetched on open, and a transcript's worth of
    // markdown would blow the storage quota.
    const slim = artifacts.map(({ content: _content, ...rest }) => rest);
    localStorage.setItem(key, JSON.stringify(slim));
  } catch {
    // Quota or private-mode failure is not worth surfacing - the in-memory
    // list still works for this session.
  }
}

function flatten(nodes: FileNode[] | undefined, out: FileNode[] = []): FileNode[] {
  for (const n of nodes ?? []) {
    out.push(n);
    if (n.children) flatten(n.children, out);
  }
  return out;
}

export const useArtifactStore = create<ArtifactState>((set, get) => ({
  artifacts: [],
  projectKey: null,
  status: 'idle',
  error: null,
  previewArtifact: null,
  previewContent: null,
  previewLoading: false,

  loadArtifacts: async (dir: string) => {
    const root = dir?.trim();
    if (!root) {
      set({ artifacts: [], projectKey: null, status: 'idle', error: null });
      return;
    }
    const key = projectKeyFor(root);
    if (get().projectKey === key && get().status === 'ready') return;

    // Show the persisted list immediately so a reload does not flash empty.
    const cached = readPersisted(storageKey(key));
    set({ projectKey: key, status: 'loading', error: null, artifacts: cached });

    let listed: FileNode[] = [];
    let base = joinPath(root, ARTIFACT_DIR);
    try {
      const res = await listDirectory(base, [], 0);
      listed = flatten(res?.nodes);
    } catch {
      // `.haru/artifacts/` is only created once a plan is written; fall back to
      // `.haru/` so plans written by an older build are still found.
      base = joinPath(root, '.haru');
      try {
        const res = await listDirectory(base, [], 0);
        listed = flatten(res?.nodes);
      } catch (err) {
        set({ status: 'error', error: errText(err), artifacts: cached });
        return;
      }
    }

    const files = listed.filter((n) => !n.is_dir && isArtifactFile(n.name));
    const artifacts: Artifact[] = await Promise.all(
      files.map(async (node) => {
        const base_ = {
          type: inferType(node.name),
          path: node.absolute_path || joinPath(base, node.name),
          title: titleFromName(node.name),
        } as Artifact;
        try {
          // viewer_kind is sandbox-scoped by lib/api/files.ts.
          const kind = await viewerKind(base_.path);
          if (typeof kind?.size === 'number') base_.size = kind.size;
        } catch {
          // Size is decoration; a failure here must not hide the artifact.
        }
        return base_;
      }),
    );

    artifacts.sort((a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0) || a.title.localeCompare(b.title));
    writePersisted(storageKey(key), artifacts);
    // A late arrival from a previous project must not overwrite this one.
    if (get().projectKey !== key) return;
    set({ artifacts, status: 'ready', error: null });
  },

  openArtifact: (artifact: Artifact) => {
    set({ previewArtifact: artifact, previewContent: artifact.content ?? null, previewLoading: false });
    if (artifact.content !== undefined) return;
    set({ previewLoading: true });
    void readFile(artifact.path)
      .then((content) => {
        if (get().previewArtifact?.path !== artifact.path) return;
        const trimmed = content.length > PREVIEW_LIMIT ? `${content.slice(0, PREVIEW_LIMIT)}\n\n… truncated …` : content;
        set({ previewContent: trimmed, previewLoading: false });
      })
      .catch((err) => {
        if (get().previewArtifact?.path !== artifact.path) return;
        set({ previewContent: null, previewLoading: false, error: errText(err) });
      });
  },

  deleteArtifact: async (artifact: Artifact) => {
    const before = get().artifacts;
    // Optimistic: the overlay closes on the next line, so the row must go
    // before the filesystem call resolves.
    set({ artifacts: before.filter((a) => a.path !== artifact.path) });
    const key = get().projectKey;
    if (key) writePersisted(storageKey(key), get().artifacts);
    try {
      await fsDeletePath(artifact.path);
    } catch (err) {
      set({ artifacts: before, error: `Could not delete ${artifact.title}: ${errText(err)}` });
      throw err;
    }
  },

  closeArtifact: () => {
    set({ previewArtifact: null, previewContent: null, previewLoading: false });
  },

  clearError: () => set({ error: null }),
}));

function errText(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === 'string') return e;
  return 'Unknown error';
}

/** Resolve a `[ARTIFACT_WIDGET:path]` tag to a loaded artifact, if any. */
export function findArtifact(artifacts: Artifact[], path: string): Artifact | undefined {
  const norm = path.replace(/\\/g, '/');
  return (
    artifacts.find((a) => a.path === path) ??
    artifacts.find((a) => a.path.replace(/\\/g, '/') === norm) ??
    artifacts.find((a) => a.path.replace(/\\/g, '/').endsWith(`/${norm}`)) ??
    artifacts.find((a) => norm.endsWith(a.path.replace(/\\/g, '/')))
  );
}
