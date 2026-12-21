import { invoke } from '../transport';
import type { FileReadResult, LinesReadResult, GrepResult, DirEntry, FindFilesResult } from '../../store/haruStore';

export async function agentReadFile(sandboxRoot: string, path: string, maxLines?: number): Promise<FileReadResult> {
  return invoke<FileReadResult>('agent_read_file', { sandboxRoot, path, maxLines });
}

export async function agentReadLines(
  sandboxRoot: string,
  path: string,
  startLine: number,
  endLine: number,
): Promise<LinesReadResult> {
  return invoke<LinesReadResult>('agent_read_lines', { sandboxRoot, path, startLine, endLine });
}

export async function agentGrep(
  sandboxRoot: string,
  pattern: string,
  path: string,
  caseSensitive?: boolean,
  maxMatches?: number,
): Promise<GrepResult> {
  return invoke<GrepResult>('agent_grep', { sandboxRoot, pattern, path, caseSensitive, maxMatches });
}

export async function agentListDir(sandboxRoot: string, path: string): Promise<DirEntry[]> {
  return invoke<DirEntry[]>('agent_list_dir', { sandboxRoot, path });
}

export async function agentFindFiles(sandboxRoot: string, pattern: string, maxResults?: number): Promise<FindFilesResult> {
  return invoke<FindFilesResult>('agent_find_files', { sandboxRoot, pattern, maxResults });
}

export async function searchMemorySemantic(
  dir: string,
  query: string,
  limit?: number,
): Promise<Array<{ key: string; value: string; chunk_index: number; relevance: number }>> {
  return invoke('search_memory_semantic', { dir, query, limit });
}

export async function formatMemoryForPrompt(dir: string, query: string): Promise<string> {
  return invoke<string>('format_memory_for_prompt', { dir, query });
}

export async function reindexMemory(dir: string): Promise<number> {
  return invoke<number>('reindex_memory', { dir });
}
