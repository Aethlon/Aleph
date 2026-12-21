import { invoke } from '../transport';

/**
 * Bug Hunter backend contract.
 *
 * Bug Hunter records recurring agent loops and runtime errors per project and
 * lets the Dashboard list, dismiss, clear and re-scan them. The commands are
 * optional in web/test environments, so callers must degrade quietly.
 */

export type BugHunterSeverity = 'info' | 'warning' | 'critical';

export interface BugHunterFinding {
  id: string;
  kind: string;
  severity: BugHunterSeverity;
  session_id?: string | null;
  project_dir?: string | null;
  title: string;
  detail: string;
  occurrences: number;
  detected_at_ms: number;
  updated_at_ms: number;
  dismissed_at_ms?: number | null;
}

export function bugHunterList(): Promise<BugHunterFinding[]> {
  return invoke<BugHunterFinding[]>('bug_hunter_list');
}

export function bugHunterDismiss(id: string): Promise<BugHunterFinding | boolean | null> {
  return invoke<BugHunterFinding | boolean | null>('bug_hunter_dismiss', { id });
}

export function bugHunterClear(): Promise<number | boolean | null> {
  return invoke<number | boolean | null>('bug_hunter_clear');
}

export function bugHunterScan(dir?: string | null): Promise<BugHunterFinding[] | null> {
  return invoke<BugHunterFinding[] | null>('bug_hunter_scan', dir ? { dir } : undefined);
}

/** The Bug Hunter crew room, created on first use and reused afterwards. */
export interface BugHunterSetup {
  bot_id: string;
  bot_name: string;
  room_id: string;
  room_title: string;
  created_bot: boolean;
  created_room: boolean;
}

/** Ensure the Bug Hunter bot and its room exist; open `room_id` afterwards. */
export function bugHunterSetup(): Promise<BugHunterSetup> {
  return invoke<BugHunterSetup>('bug_hunter_setup');
}

/** Bug Hunter crew member state, used by Settings -> Crew. */
export interface BugHunterState {
  bot_id: string;
  bot_name: string;
  enabled: boolean;
  dir: string;
}

export function bugHunterState(): Promise<BugHunterState> {
  return invoke<BugHunterState>('bug_hunter_state');
}

export function bugHunterSetEnabled(enabled: boolean): Promise<BugHunterState> {
  return invoke<BugHunterState>('bug_hunter_set_enabled', { enabled });
}
