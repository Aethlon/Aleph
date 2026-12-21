/**
 * The hook, driven the way the panel drives it.
 *
 * The client and the model are pinned in `hierarchy.test.ts`; what is left to
 * prove here is that the HOOK wires them together without the two failure modes
 * that only exist once effects and clicks meet:
 *
 *   1. A level request is fired ONCE per click. `markLoading` replaces the tree,
 *      which re-runs the effect that asked for it; a hook that re-asks on each of
 *      those renders turns one click into a dozen requests for the same node.
 *   2. A recursive answer does not schedule another request. The model marks the
 *      self-reference unexpandable, and the hook has to honour that - the guard
 *      living only in the row renderer would leave the descent open to anything
 *      else that can call `toggle`.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, renderHook, waitFor } from '@testing-library/react';

const h = vi.hoisted(() => ({
  /** Answers per method; a method absent from the map answers `null`. */
  answers: new Map<string, unknown>(),
  /** Method -> how many times it was asked. */
  asked: new Map<string, number>(),
  /** Methods that reject. */
  failures: new Map<string, string>(),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'lsp_start') return Promise.resolve('ts-1');
    if (cmd === 'lsp_list') {
      return Promise.resolve([{ server_id: 'ts-1', capabilities: { callHierarchyProvider: true, typeHierarchyProvider: true } }]);
    }
    if (cmd === 'lsp_send_request') {
      const method = String(args?.method ?? '');
      h.asked.set(method, (h.asked.get(method) ?? 0) + 1);
      const failure = h.failures.get(method);
      if (failure) return Promise.reject(new Error(failure));
      return Promise.resolve(h.answers.get(method) ?? null);
    }
    return Promise.resolve(null);
  },
}));

vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock('../../lib/editor/monacoSetup', () => ({
  pathToUri: (path: string) => `file:///${path.replace(/\\/g, '/')}`,
  extForName: (name: string) => /\.([A-Za-z0-9]+)$/.exec(name)?.[1].toLowerCase() ?? '',
}));

import { LspClient, setLspClient, type HierarchySymbol } from '../../lib/lsp/lspClient';
import { hierarchyKey } from '../../lib/lsp/hierarchy';
import { getLanguageRegistry } from '../../lib/lsp/languages';
import { useHierarchy } from '../useHierarchy';

const PATH = 'C:/proj/src/app.ts';

function item(name: string, file: string, line: number): HierarchySymbol {
  return {
    name,
    kind: 12,
    uri: `file:///C:/proj/${file}`,
    range: { start: { line, character: 0 }, end: { line: line + 3, character: 1 } },
    selectionRange: { start: { line, character: 4 }, end: { line, character: 4 + name.length } },
  };
}

const WALK = item('walk', 'src/app.ts', 10);
const BOOT = item('boot', 'src/boot.ts', 4);

function incoming(from: HierarchySymbol, callLine: number) {
  return { from, fromRanges: [{ start: { line: callLine, character: 2 }, end: { line: callLine, character: 8 } }] };
}

async function startClient(): Promise<void> {
  const client = new LspClient();
  setLspClient(client);
  await client.startServer('ts', 'C:/proj');
}

/**
 * A singleton with no server for `ts` - which is what "no language server is
 * running for this language" looks like from the hook.
 *
 * Reached by handing the client an id map it cannot have found anything in,
 * rather than by stubbing `isRunning`: the hook asks the real client, so the state
 * under test is the one the app is in when a language has no installed server.
 */
function setNoServer(): void {
  const client = new LspClient();
  // The private id map is what `isRunning` reads, and a fresh client has nothing
  // in it - which is the state a language with no installed server is in.
  (client as unknown as { serverIds: Map<string, string> }).serverIds = new Map();
  setLspClient(client);
}

beforeEach(async () => {
  h.answers.clear();
  h.asked.clear();
  h.failures.clear();
  getLanguageRegistry().register({
    name: 'typescript',
    language_id: 'typescript',
    command: 'typescript-language-server',
    args: [],
    file_extensions: ['ts'],
    enabled: true,
  });
  await startClient();
});

afterEach(() => {
  vi.useRealTimers();
});

describe('useHierarchy', () => {
  it('roots the tree on the symbol at the caret', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));

    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));
    expect(result.current.tree.nodes[0].item.name).toBe('walk');
    expect(h.asked.get('textDocument/prepareCallHierarchy')).toBe(1);
    // Settled, not still running: the tree is a result, and the loading flag has
    // to agree or the card keeps its ProgressDots forever.
    expect(result.current.loading).toBe(false);
  });

  it('asks for a level exactly once per click', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(BOOT, 22)]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));

    await act(async () => {
      result.current.toggle([hierarchyKey(WALK)]);
    });
    await waitFor(() => expect(result.current.tree.nodes[0].children).toHaveLength(1));

    // `markLoading` replaced the tree at least twice while this was in flight;
    // each of those renders re-ran the effect. One request, not three.
    expect(h.asked.get('callHierarchy/incomingCalls')).toBe(1);
    expect(result.current.tree.nodes[0].children[0].item.name).toBe('boot');
  });

  it('a second click on an answered row collapses it instead of re-asking', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(BOOT, 22)]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));
    await act(async () => {
      result.current.toggle([hierarchyKey(WALK)]);
    });
    await waitFor(() => expect(result.current.tree.nodes[0].children).toHaveLength(1));

    await act(async () => {
      result.current.toggle([hierarchyKey(WALK)]);
    });
    await waitFor(() => expect(result.current.tree.nodes[0].children).toHaveLength(0));
    // Still one: a collapse must not spend a request either.
    expect(h.asked.get('callHierarchy/incomingCalls')).toBe(1);
  });

  it('a recursive answer schedules nothing further', async () => {
    // `incomingCalls` on a self-recursive function answers with itself, forever.
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(WALK, 12)]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));

    await act(async () => {
      result.current.toggle([hierarchyKey(WALK)]);
    });
    await waitFor(() => expect(result.current.tree.nodes[0].children).toHaveLength(1));
    const selfReference = result.current.tree.nodes[0].children[0];
    expect(selfReference.recursive).toBe(true);

    // And the hook refuses to expand it, so no second request is ever made for
    // the same node no matter who calls `toggle`.
    await act(async () => {
      result.current.toggle([hierarchyKey(WALK), hierarchyKey(WALK)]);
    });
    expect(h.asked.get('callHierarchy/incomingCalls')).toBe(1);
    expect(result.current.tree.nodes[0].children).toHaveLength(1);
  });

  it('a transient failure leaves a Retry that works', async () => {
    h.failures.set('textDocument/prepareCallHierarchy', 'LSP request timed out');
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));

    await waitFor(() => expect(result.current.tree.error).toBeTruthy());
    // Not the unsupported state: a timeout is transient and says so.
    expect(result.current.tree.unsupported).toBe(false);

    h.failures.clear();
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    await act(async () => {
      result.current.retry();
    });
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));
    expect(result.current.tree.error).toBeNull();
  });

  it('an unsupported server reports the unsupported state, once', async () => {
    h.failures.set('textDocument/prepareCallHierarchy', 'Method not found');
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));

    await waitFor(() => expect(result.current.tree.unsupported).toBe(true));
    // No retry button belongs on this card, so the hook offers nothing to retry.
    expect(h.asked.get('textDocument/prepareCallHierarchy')).toBe(1);
  });

  it('says so when the language has no server at all', async () => {
    setNoServer();
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));

    await waitFor(() => expect(result.current.tree.error).toMatch(/no language server/i));
    expect(h.asked.get('textDocument/prepareCallHierarchy')).toBeUndefined();
  });

  it('switching family re-asks with the other method and opens on its direction', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    h.answers.set('textDocument/prepareTypeHierarchy', [item('Shape', 'src/shape.ts', 3)]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));

    await act(async () => {
      result.current.setKind('type');
    });
    await waitFor(() => expect(result.current.tree.nodes[0].item.name).toBe('Shape'));
    // A type hierarchy opens on supertypes, not on the call hierarchy's default.
    expect(result.current.direction).toBe('supertypes');
    expect(result.current.tree.direction).toBe('supertypes');
  });

  it('rejects a direction the family does not have', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));

    await act(async () => {
      result.current.setDirection('subtypes');
    });
    // A call hierarchy has no subtypes; the switch simply did not move.
    expect(result.current.direction).toBe('incoming');

    await act(async () => {
      result.current.setDirection('outgoing');
    });
    await waitFor(() => expect(result.current.tree.direction).toBe('outgoing'));
  });

  it('roots on a picked symbol instead of the caret, without a request', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [WALK]);
    const { result } = renderHook(() => useHierarchy(PATH, 11, 5));
    await waitFor(() => expect(result.current.tree.nodes).toHaveLength(1));
    h.asked.clear();

    const picked = item('paint', 'src/paint.ts', 2);
    await act(async () => {
      result.current.focusSymbol(picked);
    });
    await waitFor(() => expect(result.current.tree.nodes[0].item.name).toBe('paint'));
    // A document symbol is already an item, so re-preparing it would be a wasted
    // round trip for an answer the panel already has.
    expect(h.asked.size).toBe(0);
  });
});