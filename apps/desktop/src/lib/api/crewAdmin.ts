import { invoke } from '../transport';
import type { BotProfile } from './bots';

/**
 * Crew admin surface: sync a local crew profile to the server, export/import a
 * single profile, and export/import a full backup. All domain logic and
 * validation live in the Rust `crew_admin` module.
 */

export interface CrewSyncResult {
  action: string;
  remote_agent_id: string;
  remote_name: string;
}

export function crewSyncLocalBot(botId: string): Promise<CrewSyncResult> {
  return invoke<CrewSyncResult>('crew_sync_local_bot', { botId });
}

export function crewProfileExport(botId: string): Promise<string> {
  return invoke<string>('crew_profile_export', { botId });
}

export function crewProfileImport(
  json: string,
  dir: string,
): Promise<BotProfile> {
  return invoke<BotProfile>('crew_profile_import', { json, dir });
}

export function crewBackupExport(): Promise<string> {
  return invoke<string>('crew_backup_export', {});
}

export function crewBackupImport(json: string): Promise<number> {
  return invoke<number>('crew_backup_import', { json });
}
