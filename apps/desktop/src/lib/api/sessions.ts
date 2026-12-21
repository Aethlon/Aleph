import { invoke } from '../transport';

export interface WslDistro {
  name: string;
  wsl_version: number;
  is_default: boolean;
  state: string;
}

export interface SessionMeta {
  id: string;
  cwd: string;
  shell?: string;
  title: string;
  tab_type: string;
  cols: number;
  rows: number;
  created_at: number;
  last_active: number;
}

export async function createSession(rows: number, cols: number, cwd?: string): Promise<string> {
  return invoke<string>('create_session', { rows, cols, cwd });
}

export async function startSessionReader(sessionId: string): Promise<void> {
  return invoke('start_session_reader', { sessionId });
}

export async function writeToSession(sessionId: string, input: string): Promise<void> {
  return invoke('write_to_session', { sessionId, input });
}

export async function resizeSession(sessionId: string, rows: number, cols: number): Promise<void> {
  return invoke('resize_session', { sessionId, rows, cols });
}

export async function closeSession(sessionId: string): Promise<void> {
  return invoke('close_session', { sessionId });
}

export async function discoverWslDistros(): Promise<WslDistro[]> {
  return invoke<WslDistro[]>('discover_wsl_distros');
}

export async function saveSessionMeta(dir: string, session: SessionMeta): Promise<void> {
  return invoke('save_session_meta', { dir, session });
}

export async function deleteSession(dir: string, sessionId: string): Promise<void> {
  return invoke('delete_session_from_store', { dir, sessionId });
}

export async function loadPersistedSessions(dir: string): Promise<SessionMeta[]> {
  return invoke<SessionMeta[]>('load_persisted_sessions', { dir });
}

// ── Enhanced terminal commands (Zed-inspired) ───────────────────────────

/**
 * Spawn a PTY under a caller-chosen id.
 *
 * The id is generated BEFORE this call so the frontend can register its
 * `terminal:output:{id}` / `terminal-exited:{id}` listeners first. Tauri events
 * are not buffered: spawning before subscribing loses the shell's first bytes
 * (the prompt), which is how a healthy terminal ends up as a black pane.
 */
export async function terminalCreate(
  id: string,
  rows: number,
  cols: number,
  shell?: string,
  cwd?: string,
  env?: string[],
): Promise<string> {
  return invoke<string>('terminal_create', { id, shell, cwd, env, rows, cols });
}

export async function terminalWrite(id: string, data: string): Promise<void> {
  return invoke('terminal_write', { id, data });
}

export async function terminalResize(id: string, rows: number, cols: number): Promise<void> {
  return invoke('terminal_resize', { id, rows, cols });
}

export async function terminalKill(id: string): Promise<void> {
  return invoke('terminal_kill', { id });
}

export async function terminalGetLines(id: string, from: number, count: number): Promise<string[]> {
  return invoke<string[]>('terminal_get_lines', { id, from, count });
}

export async function terminalSearch(id: string, query: string): Promise<number[]> {
  return invoke<number[]>('terminal_search', { id, query });
}

export async function terminalList(): Promise<string[]> {
  return invoke<string[]>('terminal_list');
}
