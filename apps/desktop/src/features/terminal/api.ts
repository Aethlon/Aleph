// Terminal persistence IPC.
//
// `lib/api/sessions.ts` predates the terminal session record (it persists a
// row keyed by the terminal's own `cwd`, so a terminal that `cd`s into a
// subdirectory becomes unrestorable). These wrappers talk to the record table
// that fixes that, and live here so the terminal feature owns its own wire
// contract instead of growing `lib/api/` for a single consumer.
//
// Shapes mirror `backend/src/sessions.rs::TerminalSessionRecord`.

import { invoke } from '@tauri-apps/api/core';
import type { PersistedTerminalSession } from './sessionPersistence';

export async function saveTerminalSession(
  record: PersistedTerminalSession,
): Promise<void> {
  await invoke('save_terminal_session', { record });
}

export async function loadTerminalSessions(
  projectDir: string,
): Promise<PersistedTerminalSession[]> {
  const rows = await invoke<PersistedTerminalSession[]>('load_terminal_sessions', {
    projectDir,
  });
  return Array.isArray(rows) ? rows : [];
}

export async function deleteTerminalSession(projectDir: string, id: string): Promise<void> {
  await invoke('delete_terminal_session', { projectDir, id });
}

/** Cheap write for the OSC 7 listener - only the working directory moves. */
export async function touchTerminalSessionCwd(
  projectDir: string,
  id: string,
  cwd: string,
): Promise<void> {
  await invoke('touch_terminal_session_cwd', { projectDir, id, cwd });
}
