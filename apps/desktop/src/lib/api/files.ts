import { invoke } from '../transport';
import type { FileNode } from '../../store/types';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';

export async function listDirectory(
  path: string,
  expanded?: string[],
  epoch?: number,
): Promise<{ epoch: number; nodes: FileNode[] }> {
  return invoke('list_directory', { path, expanded, epoch });
}

export async function readFile(path: string): Promise<string> {
  return invoke<string>('read_file', { path });
}

/**
 * A classified text read: the content plus the facts about the bytes that the
 * editor needs and `read_file` does not report.
 *
 * `mtimeMs` is the half of the reload guard that lives on this side of IPC. Pair
 * it with the buffer version at read time; on the next reload, re-read and
 * compare both before writing anything into the buffer. See
 * `store/bufferReload.ts` for the full guard.
 */
export interface TextFile {
  path: string;
  content: string;
  /** 'utf-8' | 'utf-16le' | 'utf-16be' */
  encoding: string;
  hasBom: boolean;
  /** 'lf' | 'crlf' | 'none' — REPORTED, never normalised. See the note below. */
  lineEnding: string;
  sizeBytes: number;
  /** ms since the unix epoch, or null if the filesystem will not say. */
  mtimeMs: number | null;
}

/**
 * Why a file could not be opened as text, carrying its own next action.
 *
 * This is Zed's rule from `invalid_item_view.rs`: an unopenable file gets a
 * message, the ROOT CAUSE, and an "Open in Default App" button - not a dead
 * error. `retryable` is false for the cases where "Try Again" is a red herring
 * (Zed's project panel strips the button for exactly this reason,
 * `project_panel.rs:966-968`): retrying a binary file or a 6 GB file will not
 * make either of them open.
 */
export type FileRefusalReason = 'binary' | 'too_large' | 'undecodable' | 'not_a_file' | 'io';

export interface FileRefusal {
  path: string;
  reason: FileRefusalReason;
  /** One line, suitable for display as-is. Never empty. */
  cause: string;
  /** Present only for a size refusal, so the UI can show the number. */
  sizeBytes?: number;
  retryable: boolean;
}

/** Narrow an unknown rejection to a structured refusal from `fs_read_text`. */
export function isFileRefusal(e: unknown): e is FileRefusal {
  return (
    typeof e === 'object' &&
    e !== null &&
    typeof (e as FileRefusal).reason === 'string' &&
    typeof (e as FileRefusal).cause === 'string' &&
    typeof (e as FileRefusal).retryable === 'boolean'
  );
}

/**
 * Read a file as classified text.
 *
 * Sandbox-scoped through the same `sandboxRoot()` as every other `fs_*` call.
 * Rejects with a {@link FileRefusal} rather than a bare string whenever the
 * backend can say WHY, which is what lets the UI offer "Open in Default App"
 * instead of a dead error. Callers that only want a string and do not care
 * about the classification should keep using {@link readFile}.
 */
export async function readTextFile(path: string): Promise<TextFile> {
  return invoke<TextFile>('fs_read_text', { path, sandboxRoot: sandboxRoot() });
}

/**
 * Project root that every scoped `fs_*` / `viewer_*` backend command is
 * contained to. The Rust side routes the path through
 * `agent_tools::check_scope` and refuses anything outside it, but ONLY when
 * this argument is present - omit it and the command logs a warning and runs
 * unscoped. Centralised here so no call site can forget it.
 *
 * `currentProject.path` is the canonical project dir (AppShell resolves the
 * same precedence); `currentDir` is the legacy fallback. Returns `null` only
 * when no project is open, where there is no legitimate path to operate on.
 */
export function sandboxRoot(): string | null {
  const root = useHaruStore.getState().currentProject?.path || useStore.getState().currentDir;
  return root && root.trim() ? root : null;
}

export async function writeFile(path: string, content: string): Promise<void> {
  return invoke('fs_write_file', { path, content, sandboxRoot: sandboxRoot() });
}

export async function runFile(sessionId: string, file: string, runnerOverride?: string): Promise<void> {
  return invoke('fs_run_file', { sessionId, file, runnerOverride, sandboxRoot: sandboxRoot() });
}

export interface ViewerKindResult {
  kind: 'directory' | 'text' | 'image' | 'pdf' | 'binary' | 'too_large';
  size?: number;
  /** 'utf-8' | 'utf-16le' | 'utf-16be' — only meaningful for kind: 'text'. */
  encoding?: string;
  /** 'lf' | 'crlf' | 'none'. Reported, never normalised. */
  lineEnding?: string;
  mime?: string;
  /**
   * What the classifier matched, for kind: 'binary'. Absent when the file was
   * called binary on control-character density rather than a magic number. A
   * refusal the user can act on has to say why.
   */
  cause?: string;
}

export async function viewerKind(path: string): Promise<ViewerKindResult> {
  return invoke('viewer_kind', { path, sandboxRoot: sandboxRoot() });
}

export async function viewerReadChunk(path: string, offset: number, len: number): Promise<number[]> {
  return invoke('viewer_read_chunk', { path, offset, len, sandboxRoot: sandboxRoot() });
}

export async function resolveDir(dir: string): Promise<string> {
  return invoke<string>('resolve_dir', { dir });
}

export async function fsCreateFile(path: string, contents?: string | null): Promise<void> {
  return invoke('fs_create_file', { path, contents: contents ?? null, sandboxRoot: sandboxRoot() });
}

export async function fsCreateDir(path: string): Promise<void> {
  return invoke('fs_create_dir', { path, sandboxRoot: sandboxRoot() });
}

export async function fsRenamePath(from: string, to: string): Promise<void> {
  return invoke('fs_rename_path', { from, to, sandboxRoot: sandboxRoot() });
}

export async function fsDeletePath(path: string, useTrash = true): Promise<void> {
  return invoke('fs_delete_path', { path, useTrash, sandboxRoot: sandboxRoot() });
}

export async function fsExists(path: string): Promise<boolean> {
  return invoke<boolean>('fs_exists', { path, sandboxRoot: sandboxRoot() });
}
