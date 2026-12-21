// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { existsSync } from 'node:fs';
// @ts-expect-error - as above
import { dirname, resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

declare const process: { cwd(): string };
import {
  AGENT_UI_INVENTORY,
  agentUiByArea,
  agentUiCounts,
  getAgentUiEntry,
} from '../registry';

describe('@haru/agent-ui registry', () => {
  it('covers the 100-name inventory exactly once', () => {
    expect(AGENT_UI_INVENTORY).toHaveLength(100);
    expect(new Set(AGENT_UI_INVENTORY.map((entry) => entry.name)).size).toBe(100);
  });

  it('reports coherent counts', () => {
    const counts = agentUiCounts();
    expect(counts).toEqual({ exists: 50, alias: 50, missing: 0 });
    expect(counts.exists + counts.alias + counts.missing).toBe(100);
  });

  it('never points a missing name at a file', () => {
    for (const entry of AGENT_UI_INVENTORY.filter((item) => item.status === 'missing')) {
      expect(entry.file).toBeNull();
    }
  });

  it('points every exists/alias name at a module path', () => {
    for (const entry of AGENT_UI_INVENTORY.filter((item) => item.status !== 'missing')) {
      expect(entry.file, entry.name).toMatch(/\.(ts|tsx|css)$/);
    }
  });

  it('points every file at a module that exists', () => {
    // Walk up from the runner's cwd to the folder that owns the src tree; this
    // works whether vitest is launched from apps/desktop or the repo root.
    const findSrcRoot = (): string | undefined => {
      for (let dir = process.cwd(); ; dir = dirname(dir)) {
        for (const candidate of [resolve(dir, 'src'), resolve(dir, 'apps/desktop/src')]) {
          if (existsSync(resolve(candidate, 'packages/agent-ui/registry.ts'))) return candidate;
        }
        if (dirname(dir) === dir) return undefined;
      }
    };
    const srcRoot = findSrcRoot();
    expect(srcRoot, 'could not locate the src tree').toBeDefined();
    for (const entry of AGENT_UI_INVENTORY) {
      if (!entry.file || !srcRoot) continue;
      const path = resolve(srcRoot, entry.file);
      expect(existsSync(path), `${entry.name} -> ${path}`).toBe(true);
    }
  });

  it('resolves by name and by area', () => {
    expect(getAgentUiEntry('ThreadTranscript')?.status).toBe('exists');
    expect(getAgentUiEntry('CheckpointBar')?.status).toBe('exists');
    expect(getAgentUiEntry('nope')).toBeUndefined();
    expect(agentUiByArea('approval').every((entry) => entry.area === 'approval')).toBe(true);
  });
});
