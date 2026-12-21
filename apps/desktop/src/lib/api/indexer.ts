import { invoke } from '../transport';
import type { SearchResult, IndexerStatusDetail } from '../../store/haruStore';

export async function startIndexing(dir: string): Promise<void> {
  return invoke('start_indexing', { dir });
}

export async function stopIndexing(): Promise<void> {
  return invoke('stop_indexing');
}

export async function getIndexingStatus(): Promise<string> {
  return invoke<string>('get_indexing_status');
}

export async function getIndexingStatusDetail(): Promise<IndexerStatusDetail> {
  return invoke<IndexerStatusDetail>('get_indexing_status_detail');
}

export async function searchWorkspace(dir: string, query: string): Promise<SearchResult[]> {
  return invoke<SearchResult[]>('search_workspace', { dir, query });
}

export interface IndexIgnoreResult {
  path: string;
  content: string;
  exists: boolean;
}

export async function getIndexIgnore(dir: string): Promise<IndexIgnoreResult> {
  return invoke<IndexIgnoreResult>('get_index_ignore', { dir });
}

export async function saveIndexIgnore(dir: string, content: string): Promise<{ ok: boolean; path?: string }> {
  return invoke<{ ok: boolean; path?: string }>('save_index_ignore', { dir, content });
}

export async function setActiveFile(filePath: string): Promise<void> {
  return invoke('set_active_file', { filePath });
}

export interface IndexerStats {
  files: number;
  symbols: number;
  imports: number;
  references: number;
  dependencies: number;
  chunks: number;
  summaries: number;
  impact_rows: number;
}

export async function getIndexerStats(dir: string): Promise<IndexerStats> {
  return invoke<IndexerStats>('indexer_stats', { dir });
}

export interface IndexedFileRow {
  path: string;
  language: string;
  size: number;
  symbols: number;
}

export interface IndexedSymbolRow {
  name: string;
  kind: string;
  line: number;
  path: string;
}

export interface IndexerDump {
  files: IndexedFileRow[];
  symbols: IndexedSymbolRow[];
}

export async function getIndexerDump(dir: string, query: string, limit?: number): Promise<IndexerDump> {
  return invoke<IndexerDump>('indexer_dump', { dir, query, limit });
}
