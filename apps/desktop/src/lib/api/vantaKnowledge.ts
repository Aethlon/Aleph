import { invoke } from '../transport';

export interface VantaMemoryLink {
  target_kind: string;
  target_id: string;
  relation: string;
}

export interface VantaMemory {
  id: string;
  kind: string;
  scope: string;
  scope_id: string;
  text: string;
  source: string;
  source_ref: string | null;
  confidence: number;
  status: string;
  created_ms: number;
  updated_ms: number;
  as_of_revision: number;
  half_life_days: number;
  corroboration: number;
  links: VantaMemoryLink[];
  stale_reason: string | null;
  rank: number;
}

export interface VantaMemoryCount {
  kind: string;
  scope: string;
  count: number;
}

export interface VantaNote {
  id: number;
  kind: string;
  file: string;
  symbol: string | null;
  revision: number;
  evidence: string;
  author: string;
  confidence: number;
  body: string;
  content_hash: string;
  file_hash: string;
  status: string;
  path: string;
  updated_ms: number;
  stale: boolean;
  stale_reason: string | null;
}

export interface VantaNoteSyncReport {
  imported: number;
  updated: number;
  unchanged: number;
  conflicts: number;
  retracted: number;
  skipped: number;
  notes: VantaNote[];
}

export function vantaMemoryRecall(
  dir: string,
  query?: string,
  kind?: string,
  scope?: string,
  limit?: number,
  scopeId?: string,
): Promise<VantaMemory[]> {
  return invoke<VantaMemory[]>('vanta_memory_recall', {
    dir,
    query: query ?? null,
    kind: kind ?? null,
    scope: scope ?? null,
    scopeId: scopeId ?? null,
    limit: limit ?? null,
  });
}

export function vantaMemoryTree(dir: string): Promise<VantaMemoryCount[]> {
  return invoke<VantaMemoryCount[]>('vanta_memory_tree', { dir });
}

export function vantaNotesList(
  dir: string,
  file?: string,
  query?: string,
  limit?: number,
): Promise<VantaNote[]> {
  return invoke<VantaNote[]>('vanta_notes_list', {
    dir,
    file: file ?? null,
    query: query ?? null,
    limit: limit ?? null,
  });
}

export function vantaNotesSync(dir: string): Promise<VantaNoteSyncReport> {
  return invoke<VantaNoteSyncReport>('vanta_notes_sync', { dir });
}
