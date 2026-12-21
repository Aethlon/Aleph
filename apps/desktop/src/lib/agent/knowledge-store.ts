/**
 * Typed wrapper around backend memory commands.
 * Stores and retrieves structured knowledge about project requirements,
 * decisions, architecture, and conventions.
 */
import { invoke } from '../transport';

export interface KnowledgeFact {
  key: string;
  value: string;
  confidence: number;
  source: 'user' | 'agent' | 'research' | 'inference';
  timestamp: number;
}

const FACT_PREFIX = 'haru:fact:';
const REQ_PREFIX = 'haru:req:';
const DECISION_PREFIX = 'haru:decision:';
const RESEARCH_PREFIX = 'haru:research:';
const PLAN_PREFIX = 'haru:plan:';

export async function storeFact(dir: string, fact: Omit<KnowledgeFact, 'timestamp'>): Promise<void> {
  const entry = { ...fact, timestamp: Date.now() };
  await invoke('save_memory_item', {
    dir,
    key: `${FACT_PREFIX}${fact.key}`,
    value: JSON.stringify(entry),
  });
}

export async function getFact(dir: string, key: string): Promise<KnowledgeFact | null> {
  const all = await invoke<Record<string, string>>('get_all_memory', { dir });
  const raw = all[`${FACT_PREFIX}${key}`];
  if (!raw) return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

/** `searchFacts` filters the memory rows themselves by `key`, not the unified
 *  search envelope the command also serves elsewhere. */
interface MemorySearchRow {
  key?: string;
  value: string;
}

export async function searchFacts(dir: string, query: string, limit = 10): Promise<KnowledgeFact[]> {
  const results = await invoke<MemorySearchRow[]>('search_all_memory', { dir, query, limit });
  return results
    .filter((r) => r.key?.startsWith(FACT_PREFIX))
    .map((r) => {
      try {
        return JSON.parse(r.value);
      } catch {
        return null;
      }
    })
    .filter(Boolean);
}

export async function storeRequirement(
  dir: string,
  key: string,
  value: string,
  source: KnowledgeFact['source'] = 'user',
): Promise<void> {
  await storeFact(dir, {
    key: `${REQ_PREFIX}${key}`,
    value,
    confidence: 1.0,
    source,
  });
}

export async function getRequirement(dir: string, key: string): Promise<string | null> {
  const fact = await getFact(dir, `${REQ_PREFIX}${key}`);
  return fact?.value ?? null;
}

export async function getAllRequirements(dir: string): Promise<Record<string, string>> {
  const all = await invoke<Record<string, string>>('get_all_memory', { dir });
  const reqs: Record<string, string> = {};
  for (const [k, v] of Object.entries(all)) {
    if (k.startsWith(REQ_PREFIX)) {
      const key = k.slice(REQ_PREFIX.length);
      try {
        reqs[key] = JSON.parse(v).value;
      } catch {
        reqs[key] = v;
      }
    }
  }
  return reqs;
}

export async function storeDecision(
  dir: string,
  decision: string,
  reason: string,
  alternatives?: string[],
): Promise<void> {
  await invoke('save_memory_item', {
    dir,
    key: `${DECISION_PREFIX}${Date.now()}`,
    value: JSON.stringify({ decision, reason, alternatives, timestamp: Date.now() }),
  });
}

export async function storeResearch(
  dir: string,
  topic: string,
  findings: string,
  sources: string[],
): Promise<void> {
  await invoke('save_memory_item', {
    dir,
    key: `${RESEARCH_PREFIX}${topic.replace(/[^a-zA-Z0-9]/g, '_')}`,
    value: JSON.stringify({ topic, findings, sources, timestamp: Date.now() }),
  });
}

export async function storePlan(
  dir: string,
  goal: string,
  steps: Array<{ description: string; kind: string; targetFiles?: string[] }>,
): Promise<string> {
  const planId = crypto.randomUUID();
  await invoke('save_memory_item', {
    dir,
    key: `${PLAN_PREFIX}${planId}`,
    value: JSON.stringify({ goal, steps, planId, timestamp: Date.now() }),
  });
  return planId;
}
