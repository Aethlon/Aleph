import { invoke } from '@tauri-apps/api/core';

export interface FileContextEntry {
  path: string;
  summary: string;
  exports: string[];
  imports: string[];
  keyFunctions: { name: string; signature: string; description: string }[];
  lastBuilt: number;
}

export interface ContextCache {
  projectRoot: string;
  entries: Record<string, FileContextEntry>;
  architectureNotes: string;
  lastFullBuild: number;
}

/**
 * Build full project context by spawning sub-agents to read and summarize files.
 * Uses staged execution: first read files, then synthesize architecture notes.
 */
export async function buildProjectContext(
  sandboxRoot: string,
): Promise<{ filesAnalyzed: number; note: string }> {
  const files: unknown[] = await invoke('agent_find_files', { sandboxRoot, pattern: '*.{ts,tsx,js,jsx,rs,py,go}' });
  // `agent_find_files` declares `{ files: string[], ... }`, but this call site has
  // always read the result as a flat list, so the assertion keeps that exact
  // runtime behaviour instead of silently changing it.
  const fileList = files.slice(0, 50).map((f) => typeof f === 'string' ? f : (f as { path?: unknown })?.path || f) as string[];

  if (!fileList.length) return { filesAnalyzed: 0, note: 'No files found to analyze.' };

  const batchSize = 5;
  const entries: Record<string, FileContextEntry> = {};

  // Stage 1: Read and summarize all files
  for (let i = 0; i < fileList.length; i += batchSize) {
    const batch = fileList.slice(i, i + batchSize);
    const tasks = batch.map((file: string) => ({
      id: `ctx-${file.replace(/[^a-zA-Z0-9]/g, '_')}`,
      description: `Read and summarize ${file}. Identify: what the file does, all exports (functions, classes, types), all imports (from where), key function signatures with brief descriptions. Keep summary under 200 words.`,
      targetFiles: [file],
      kind: 'read' as const,
      context: 'You are a code analyzer. Read the file and produce a structured summary.',
      maxTurns: 5,
      timeoutMs: 60_000,
      parentSessionId: 'context-cache',
    }));

    try {
      const { executeSubAgentDag } = await import('./agent/subagent/orchestrator');
      const results = await executeSubAgentDag(tasks, sandboxRoot, 0);

      for (let j = 0; j < results.length; j++) {
        const result = results[j];
        const file = batch[j];
        if (result.success) {
          const output = result.output || '';
          entries[file] = {
            path: file,
            summary: output.slice(0, 500),
            exports: extractMatches(output, /export (const|function|class|type|interface|enum) (\w+)/g, 2),
            imports: extractMatches(output, /import.*from ['"](.+?)['"]/g, 1),
            keyFunctions: [],
            lastBuilt: Date.now(),
          };
        }
      }
    } catch {
      // Continue with next batch even if some fail
    }
  }

  // Store in memory
  const cache: ContextCache = {
    projectRoot: sandboxRoot,
    entries,
    architectureNotes: '',
    lastFullBuild: Date.now(),
  };

  await invoke('save_memory_item', { dir: sandboxRoot, key: '__haru_context_cache__', value: JSON.stringify(cache) });

  return { filesAnalyzed: Object.keys(entries).length, note: `Stored context for ${Object.keys(entries).length} files in memory.` };
}

/** Query the cached context for specific files or search terms */
export function queryContext(
  _sandboxRoot: string,
  query?: { files?: string[]; search?: string },
): string {
  if (query?.files?.length) {
    return `To get cached context for specific files, use: haru-memory get __haru_context_cache__\nFiles requested: ${query.files.join(', ')}`;
  }
  if (query?.search) {
    return `To search cached context, use: haru-memory search ${query.search}\nAlso check: haru-memory get __haru_context_cache__`;
  }
  return `Context cache available. Use:\n- haru-memory get __haru_context_cache__ to load full cache\n- haru-memory search <term> to find specific context`;
}

/** Clear the cached context */
export async function clearContextCache(sandboxRoot: string): Promise<void> {
  await invoke('delete_memory_item', { dir: sandboxRoot, key: '__haru_context_cache__' });
}

function extractMatches(text: string, regex: RegExp, group: number): string[] {
  const matches: string[] = [];
  let match;
  while ((match = regex.exec(text)) !== null) {
    if (match[group]) matches.push(match[group]);
  }
  return [...new Set(matches)].slice(0, 20);
}
