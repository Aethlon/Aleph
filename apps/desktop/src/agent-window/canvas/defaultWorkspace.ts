import { invoke } from '../../lib/transport';

export interface DefaultWorkspace {
  id: string;
  name: string;
  path: string;
  is_default: boolean;
  created_at_ms: number;
}

let cached: Promise<string> | null = null;
let cachedRecord: Promise<DefaultWorkspace> | null = null;

/**
 * The global repo-independent workspace stored in the app database. It is
 * named `default` and lives under app data, never inside a repository.
 */
export function defaultWorkspace(): Promise<DefaultWorkspace> {
  if (!cachedRecord) {
    cachedRecord = (async () => {
      const record = await invoke<DefaultWorkspace>('default_workspace');
      if (!record || typeof record.path !== 'string' || !record.path.trim()) {
        throw new Error('default workspace is unavailable');
      }
      return record;
    })();
  }
  return cachedRecord;
}

/**
 * Default scratch workspace for General chat and Crew members when no project
 * is selected. Resolves to the DB-backed `default` workspace path.
 */
export function resolveDefaultWorkspaceDir(): Promise<string> {
  if (!cached) {
    cached = (async () => {
      try {
        const record = await defaultWorkspace();
        return record.path;
      } catch {
        try {
          const { appDataDir, join } = await import('@tauri-apps/api/path');
          const base = await appDataDir();
          const dir = await join(base, 'workspace', 'default');
          await invoke('fs_create_dir', { path: dir, sandboxRoot: null }).catch(() => {});
          return dir;
        } catch {
          // Non-Tauri tests/browser preview have no path bridge.
          return '.';
        }
      }
    })();
  }
  return cached;
}
