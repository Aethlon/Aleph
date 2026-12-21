import { invoke } from '../transport';

export type WorkspaceRootAccess = 'read' | 'write' | 'exec';

export interface WorkspaceRootRow {
  id: string;
  path: string;
  access: WorkspaceRootAccess;
  created_at_ms: number;
}

export interface WorkspaceRootsSnapshot {
  roots: WorkspaceRootRow[];
  full_access: boolean;
}

export function workspaceRootsSnapshot(): Promise<WorkspaceRootsSnapshot> {
  return invoke('workspace_roots_snapshot');
}

export function workspaceRootAdd(
  path: string,
  access: WorkspaceRootAccess,
): Promise<WorkspaceRootsSnapshot> {
  return invoke('workspace_root_add', { path, access });
}

export function workspaceRootRemove(id: string): Promise<WorkspaceRootsSnapshot> {
  return invoke('workspace_root_remove', { id });
}

export function workspaceFullAccessSet(enabled: boolean): Promise<WorkspaceRootsSnapshot> {
  return invoke('workspace_full_access_set', { enabled });
}
