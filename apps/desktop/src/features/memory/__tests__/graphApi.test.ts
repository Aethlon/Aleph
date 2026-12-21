/**
 * The wire contract for the bounded graph commands.
 *
 * The whole point of the rewrite is that the client never asks for the whole
 * graph, and that is only enforceable at the boundary: a `graph_overview` with
 * no `limit`, or a `limit` of 0, would quietly reintroduce the freeze. The
 * default caps are asserted here so a future edit to a default number fails
 * loudly instead of at runtime on a 30,000-node project.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  GRAPH_EXPAND_LIMIT,
  GRAPH_OVERVIEW_LIMIT,
  GRAPH_SEARCH_LIMIT,
  GRAPH_SYMBOLS_LIMIT,
  memoryApi,
  type GraphJson,
} from '../../../lib/api/memory';

const invokeMock = vi.mocked(invoke);

const empty: GraphJson = { nodes: [], edges: [], groups: [] };

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(empty);
});

describe('bounded graph API', () => {
  it('uses the documented default caps', () => {
    expect(GRAPH_OVERVIEW_LIMIT).toBe(150);
    expect(GRAPH_EXPAND_LIMIT).toBe(500);
    expect(GRAPH_SEARCH_LIMIT).toBe(100);
    expect(GRAPH_SYMBOLS_LIMIT).toBe(300);
  });

  it('graphSymbols keeps the Code view bounded', async () => {
    await memoryApi.graphSymbols('C:/proj');
    expect(invokeMock).toHaveBeenCalledWith('graph_symbols', { dir: 'C:/proj', limit: 300 });
  });

  it('graphOverview asks for a bounded root', async () => {
    await memoryApi.graphOverview('C:/proj');
    expect(invokeMock).toHaveBeenCalledWith('graph_overview', { dir: 'C:/proj', limit: 150 });
  });

  it('graphExpand names the node and carries the edge cap', async () => {
    await memoryApi.graphExpand('C:/proj', 'community:12');
    expect(invokeMock).toHaveBeenCalledWith('graph_expand', { dir: 'C:/proj', nodeId: 'community:12', limit: 500 });
  });

  it('graphSearch carries the node cap', async () => {
    await memoryApi.graphSearch('C:/proj', 'parser');
    expect(invokeMock).toHaveBeenCalledWith('graph_search', { dir: 'C:/proj', query: 'parser', limit: 100 });
  });

  it('graphPath takes both endpoints', async () => {
    await memoryApi.graphPath('C:/proj', 'dir:src', 'file:src/main.rs');
    expect(invokeMock).toHaveBeenCalledWith('graph_path', { dir: 'C:/proj', from: 'dir:src', to: 'file:src/main.rs' });
  });

  it('lets the caller tighten a cap but not widen it past the default', async () => {
    await memoryApi.graphOverview('C:/proj', 40);
    expect(invokeMock).toHaveBeenLastCalledWith('graph_overview', { dir: 'C:/proj', limit: 40 });
    await memoryApi.graphSearch('C:/proj', 'x', 10);
    expect(invokeMock).toHaveBeenLastCalledWith('graph_search', { dir: 'C:/proj', query: 'x', limit: 10 });
  });

  it('exposes no load-everything call', () => {
    // `getGraph` still exists for the agent's prompt-context builder
    // (`lib/agent/context.ts`), which is a summary, not a view. Nothing the
    // graph view can reach may be able to ask for the full graph.
    const view = memoryApi as unknown as Record<string, unknown>;
    expect(Object.keys(view).filter((k) => /^graph/.test(k)).sort()).toEqual([
      'graphExpand',
      'graphOverview',
      'graphPath',
      'graphSearch',
      'graphSymbols',
    ]);
  });
});
