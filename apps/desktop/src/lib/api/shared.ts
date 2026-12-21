import { invoke } from '../transport';

export interface SharedMemoryEntry {
  id: string;
  scope: string;
  title: string;
  body: string;
  source_project_id: string;
  source_project_path: string;
  visibility: string;
  tags: string[];
  created_at: number;
  updated_at: number;
  approved_at: number | null;
}

export interface SharedMemoryProposal {
  dir: string;
  scope: string;
  title: string;
  body: string;
  tags?: string[];
  visibility?: string;
}

export async function proposeSharedMemory(opts: SharedMemoryProposal): Promise<SharedMemoryEntry> {
  return invoke<SharedMemoryEntry>('memory_shared_propose', { ...opts });
}

export async function listSharedMemory(dir: string, visibility?: string): Promise<SharedMemoryEntry[]> {
  return invoke<SharedMemoryEntry[]>('memory_shared_list', { dir, visibility: visibility ?? null });
}

export async function approveSharedMemory(dir: string, id: string): Promise<SharedMemoryEntry> {
  return invoke<SharedMemoryEntry>('memory_shared_approve', { dir, id });
}

export async function rejectSharedMemory(dir: string, id: string): Promise<SharedMemoryEntry> {
  return invoke<SharedMemoryEntry>('memory_shared_reject', { dir, id });
}

export async function querySharedMemory(dir: string, query: string, limit?: number): Promise<SharedMemoryEntry[]> {
  return invoke<SharedMemoryEntry[]>('memory_shared_query', { dir, query, limit: limit ?? 20 });
}
