// Call / type hierarchy: the client methods, the model, and the panel's states.
//
// Three layers, three reasons this is one file:
//
//   1. THE CLIENT. Each of the six methods has to issue the right request SHAPE
//      and survive what a server actually sends back - a bare `null` for "no
//      symbol here", a non-array answer from a server that does not implement the
//      method, a `from`/`from_ranges` spelling difference. The unsupported state
//      is asserted here because it is decided here: a server that answers "method
//      not found" must produce a state the panel can render, not an empty array it
//      renders as "this function has no callers".
//
//   2. THE MODEL. The interesting case is the cycle. `incomingCalls` on a
//      recursive function answers with the function itself, and every level below
//      that is one more request - so a naive expander hangs. Asserted on a real
//      self-recursive function, on mutual recursion (A calls B calls A), on an
//      empty answer, and on a three-level tree.
//
//   3. THE PANEL. The unsupported server renders a named card rather than a blank
//      pane, and the model does not leave the panel in a loading state once the
//      answer has arrived - the "not a blank, not a hang" half of the contract,
//      asserted through the rendered component.
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor, cleanup } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  /** Every `invoke` call, so a request's method and params can be asserted. */
  calls: [] as { cmd: string; args?: Record<string, unknown> }[],
  /** The answer `lsp_send_request` gives, keyed by method. */
  answers: new Map<string, unknown>(),
  /** Methods that reject, with the message the proxy would carry. */
  failures: new Map<string, string>(),
  /** What `lsp_list` reports in the `initialize` reply. */
  capabilities: {} as Record<string, unknown>,
  /** Files the panel opened, in order. */
  opened: [] as string[],
  /** Every `haru:goto-line` the panel dispatched. */
  jumps: [] as { path: string; line: number; column: number }[],
  /** The document symbols the shared hook reports for the active file. */
  symbols: [] as unknown[],
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: Record<string, unknown>) => {
    h.calls.push({ cmd, args });
    if (cmd === 'lsp_send_request') {
      const method = String(args?.method ?? '');
      const failure = h.failures.get(method);
      if (failure) return Promise.reject(new Error(failure));
      return Promise.resolve(h.answers.has(method) ? h.answers.get(method) : null);
    }
    if (cmd === 'lsp_start') return Promise.resolve('ts-1');
    if (cmd === 'lsp_list') return Promise.resolve([{ server_id: 'ts-1', capabilities: h.capabilities }]);
    return Promise.resolve(null);
  },
}));

vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

// The panel reaches monaco for the caret. There is no editor in jsdom, so the
// shape it reads is stubbed - empty, which is the "no caret" case.
vi.mock('../../../lib/editor/monacoSetup', () => ({
  monaco: { editor: { getEditors: () => [], getModels: () => [] } },
  pathToUri: (path: string) => (path.replace(/\\/g, '/').startsWith('/') ? `file://${path}` : `file:///${path}`),
  extForName: (name: string) => {
    const m = /\.([A-Za-z0-9]+)$/.exec(name);
    return m ? m[1].toLowerCase() : '';
  },
}));

vi.mock('../../../store', () => ({
  useStore: (selector: (s: unknown) => unknown) =>
    selector({
      slidePanelActiveTab: 'C:/proj/src/app.ts',
      slidePanelTabs: [{ path: 'C:/proj/src/app.ts', name: 'app.ts', kind: 'text' }],
      openSlidePanel: async (path: string) => {
        h.opened.push(path);
      },
      setBottomDockTab: vi.fn(),
    }),
}));

vi.mock('../../../hooks/useDocumentSymbols', () => ({
  useDocumentSymbols: () => ({ symbols: h.symbols, loading: false, error: null }),
  useMonacoCursorLine: () => 1,
}));

import { getLanguageRegistry } from '../languages';
import {
  applyLevel,
  defaultDirection,
  directionsFor,
  emptyTree,
  flatten,
  hierarchyKey,
  isExpandable,
  markEmpty,
  markLoading,
  nodeAt,
  rootNode,
  HIERARCHY_MAX_DEPTH,
} from '../hierarchy';
import {
  LspClient,
  setLspClient,
  type CallHierarchyItem,
  type HierarchySymbol,
} from '../lspClient';
import HierarchyPanel from '../../../components/lsp/HierarchyPanel';

/** A `CallHierarchyItem` in the shape a real server sends. */
function item(name: string, file: string, line: number, extra: Partial<HierarchySymbol> = {}): HierarchySymbol {
  return {
    name,
    kind: 12,
    uri: `file:///C:/proj/${file}`,
    range: {
      start: { line, character: 0 },
      end: { line: line + 4, character: 1 },
    },
    selectionRange: { start: { line, character: 9 }, end: { line, character: 9 + name.length } },
    detail: 'fn()',
    data: { handle: name },
    ...extra,
  };
}

/** An `incomingCalls` / `outgoingCalls` entry, as the wire carries it. */
function incoming(from: HierarchySymbol, callLine: number) {
  return {
    from,
    fromRanges: [{ start: { line: callLine, character: 4 }, end: { line: callLine, character: 12 } }],
  };
}

function outgoing(to: HierarchySymbol, callLine: number) {
  return { to, fromRanges: [{ start: { line: callLine, character: 4 }, end: { line: callLine, character: 12 } }] };
}

/** The calls a running client made, filtered to one method. */
function callsFor(method: string): { serverId?: unknown; method?: unknown; params?: unknown }[] {
  return h.calls
    .filter((call) => call.cmd === 'lsp_send_request' && call.args?.method === method)
    .map((call) => call.args as { serverId?: unknown; method?: unknown; params?: unknown });
}

/** A started client with a registry that knows `ts`. */
async function startedClient(): Promise<LspClient> {
  const client = new LspClient();
  await client.startServer('ts', 'C:/proj');
  h.calls.length = 0;
  return client;
}

/**
 * The module singleton, started - which is what the panel reaches for.
 *
 * `setLspClient` is the seam `lspClient.ts` exposes for exactly this, and using
 * it means the panel test drives the same object the panel will.
 */
async function startedSingleton(): Promise<LspClient> {
  const client = new LspClient();
  setLspClient(client);
  await client.startServer('ts', 'C:/proj');
  h.calls.length = 0;
  return client;
}

beforeEach(() => {
  h.calls.length = 0;
  h.answers.clear();
  h.failures.clear();
  h.capabilities = {};
  h.opened.length = 0;
  h.jumps.length = 0;
  h.symbols = [];
  // Every test drives the singleton through `startedSingleton`, so no client
  // started by an earlier test can answer this one's requests.
  setLspClient(new LspClient());
  // The registry is normally filled from `lsp_get_default_configs`; the client
  // refuses to start a language it has no config for.
  getLanguageRegistry().register({
    name: 'typescript',
    language_id: 'typescript',
    command: 'typescript-language-server',
    args: [],
    file_extensions: ['ts'],
    enabled: true,
  });
});

// Registered ONCE, not per test: the panel navigates through the same
// `haru:goto-line` event the rest of the app uses, and a listener added in
// `beforeEach` would stack - so by the third panel test one click would dispatch
// three recorded jumps and the navigation assertion would fail on its own noise.
window.addEventListener('haru:goto-line', (event) => {
  const detail = (event as CustomEvent<{ path: string; line: number; column: number }>).detail;
  h.jumps.push({ path: detail.path, line: detail.line, column: detail.column });
});

// ── the client ────────────────────────────────────────────────────────────

describe('the six hierarchy methods', () => {
  it('prepareCallHierarchy asks at a position and parses a realistic answer', async () => {
    const walker = item('walk', 'src/app.ts', 10);
    h.answers.set('textDocument/prepareCallHierarchy', [walker]);
    const client = await startedClient();

    const answer = await client.prepareCallHierarchy('ts', 'file:///C:/proj/src/app.ts', 10, 9);

    expect(callsFor('textDocument/prepareCallHierarchy')).toHaveLength(1);
    expect(callsFor('textDocument/prepareCallHierarchy')[0].params).toEqual({
      textDocument: { uri: 'file:///C:/proj/src/app.ts' },
      position: { line: 10, character: 9 },
    });
    expect(answer.ok).toBe(true);
    if (!answer.ok) throw new Error('expected an answer');
    expect(answer.items).toHaveLength(1);
    expect(answer.items[0]).toMatchObject({ name: 'walk', kind: 12, detail: 'fn()', data: { handle: 'walk' } });
    // `data` is what makes the follow-up request answerable, so it has to survive.
    expect(answer.items[0].selectionRange.start).toEqual({ line: 10, character: 9 });
  });

  it('prepareTypeHierarchy uses its own method and the same position shape', async () => {
    const shape = item('Shape', 'src/shape.ts', 3);
    h.answers.set('textDocument/prepareTypeHierarchy', [shape]);
    const client = await startedClient();

    const answer = await client.prepareTypeHierarchy('ts', 'file:///C:/proj/src/shape.ts', 3, 4);

    expect(callsFor('textDocument/prepareTypeHierarchy')[0].params).toEqual({
      textDocument: { uri: 'file:///C:/proj/src/shape.ts' },
      position: { line: 3, character: 4 },
    });
    expect(answer.ok && answer.items[0].name).toBe('Shape');
  });

  it('incomingCalls sends the item back verbatim and reads the callers', async () => {
    const target = item('render', 'src/app.ts', 10);
    const caller = item('boot', 'src/boot.ts', 4);
    h.answers.set('callHierarchy/incomingCalls', [incoming(caller, 22)]);
    const client = await startedClient();

    const answer = await client.callHierarchyIncomingCalls('ts', target);

    const params = callsFor('callHierarchy/incomingCalls')[0].params as { item: CallHierarchyItem };
    // Verbatim, `data` included: a server with internal state cannot answer about
    // an item whose handle was dropped.
    expect(params.item).toEqual(target);
    if (!answer.ok) throw new Error('expected an answer');
    expect(answer.items).toHaveLength(1);
    expect(answer.items[0].from.name).toBe('boot');
    expect(answer.items[0].fromRanges[0].start.line).toBe(22);
  });

  it('outgoingCalls reads the `to` field, not `from`', async () => {
    const target = item('render', 'src/app.ts', 10);
    const callee = item('paint', 'src/paint.ts', 2);
    h.answers.set('callHierarchy/outgoingCalls', [outgoing(callee, 11)]);
    const client = await startedClient();

    const answer = await client.callHierarchyOutgoingCalls('ts', target);

    expect(callsFor('callHierarchy/outgoingCalls')[0].params).toEqual({ item: target });
    if (!answer.ok) throw new Error('expected an answer');
    expect(answer.items[0].to.name).toBe('paint');
    // Reading the wrong field is invisible here and very visible in the panel.
    expect('from' in answer.items[0]).toBe(false);
  });

  it('supertypes and subtypes send the item under `item`, as the spec requires', async () => {
    const base = item('Base', 'src/base.ts', 1);
    h.answers.set('typeHierarchy/supertypes', [base]);
    h.answers.set('typeHierarchy/subtypes', [item('Derived', 'src/derived.ts', 7)]);
    const client = await startedClient();

    const up = await client.typeHierarchySupertypes('ts', base);
    const down = await client.typeHierarchySubtypes('ts', base);

    expect(callsFor('typeHierarchy/supertypes')[0].params).toEqual({ item: base });
    expect(callsFor('typeHierarchy/subtypes')[0].params).toEqual({ item: base });
    expect(up.ok && up.items[0].name).toBe('Base');
    expect(down.ok && down.items[0].name).toBe('Derived');
  });

  it('tolerates the `from_ranges` spelling and a malformed range', async () => {
    h.answers.set('callHierarchy/incomingCalls', [
      { from: item('a', 'src/a.ts', 1), from_ranges: [{ start: { line: 3, character: 2 } }] },
      { from: item('b', 'src/b.ts', 1), fromRanges: [{ start: { line: 'nope' } }, { nothing: true }] },
    ]);
    const client = await startedClient();

    const answer = await client.callHierarchyIncomingCalls('ts', item('x', 'src/x.ts', 1));

    if (!answer.ok) throw new Error('expected an answer');
    expect(answer.items).toHaveLength(2);
    // A range with no start is dropped rather than rendered as line 0.
    expect(answer.items[0].fromRanges[0].start).toEqual({ line: 3, character: 2 });
    expect(answer.items[1].fromRanges).toEqual([]);
  });

  it('a `null` answer is an empty result, not a failure', async () => {
    // The spec allows `null` for "no symbol at this position", and that is a
    // result the panel can render - unlike a rejected request.
    h.answers.set('textDocument/prepareCallHierarchy', null);
    const client = await startedClient();

    const answer = await client.prepareCallHierarchy('ts', 'file:///C:/proj/src/app.ts', 1, 1);

    expect(answer).toEqual({ ok: true, items: [] });
  });

  it('an extension with no running server fails rather than pretending', async () => {
    const client = new LspClient();
    const answer = await client.prepareCallHierarchy('zig', 'file:///a.zig', 0, 0);
    expect(answer).toEqual({ ok: false, reason: 'failed' });
  });
});

// ── the unsupported server ────────────────────────────────────────────────

describe('a server without the capability', () => {
  it('reports "method not found" as unsupported, and asks exactly once', async () => {
    h.failures.set('textDocument/prepareCallHierarchy', 'Method not found (-32601)');
    const client = await startedClient();

    const first = await client.prepareCallHierarchy('ts', 'file:///C:/proj/src/app.ts', 1, 1);
    const second = await client.prepareCallHierarchy('ts', 'file:///C:/proj/src/app.ts', 2, 2);

    expect(first).toEqual({ ok: false, reason: 'unsupported' });
    expect(second).toEqual({ ok: false, reason: 'unsupported' });
    // Asked once. A server that cannot answer must not cost a round trip per
    // keystroke, and the panel must have something to render meanwhile.
    expect(callsFor('textDocument/prepareCallHierarchy')).toHaveLength(1);
    expect(client.callHierarchySupport('ts')).toBe('missing');
  });

  it('a non-array answer is unsupported too - that is what a missing method sends', async () => {
    h.answers.set('textDocument/prepareTypeHierarchy', { error: 'not implemented' });
    const client = await startedClient();

    expect(await client.prepareTypeHierarchy('ts', 'file:///a.ts', 0, 0)).toEqual({
      ok: false,
      reason: 'unsupported',
    });
    expect(client.typeHierarchySupport('ts')).toBe('missing');
  });

  it('a TIMEOUT is a retryable failure, never a missing feature', async () => {
    // The distinction is the whole reason a transient failure is retried: a 30s
    // timeout while gopls is still indexing must not be remembered as "this
    // server has no call hierarchy", which is how a feature ends up permanently
    // off after one slow start.
    h.failures.set('textDocument/prepareCallHierarchy', 'LSP request timed out');
    const client = await startedClient();

    expect(await client.prepareCallHierarchy('ts', 'file:///a.ts', 0, 0)).toEqual({
      ok: false,
      reason: 'failed',
    });
    expect(callsFor('textDocument/prepareCallHierarchy')).toHaveLength(1);

    // Asked again, and the retry succeeds.
    h.failures.clear();
    h.answers.set('textDocument/prepareCallHierarchy', [item('later', 'src/app.ts', 2)]);
    const retry = await client.prepareCallHierarchy('ts', 'file:///a.ts', 0, 0);
    expect(retry.ok && retry.items[0].name).toBe('later');
    expect(callsFor('textDocument/prepareCallHierarchy')).toHaveLength(2);
  });

  it('the declaration is a hint, not a gate', async () => {
    // A server whose `initialize` reply was read before the handshake settled
    // says nothing about call hierarchy. If that silence were read as "missing",
    // a perfectly capable server would never be asked - so silence is `unknown`
    // and the request is still spent.
    h.capabilities = {};
    h.answers.set('textDocument/prepareCallHierarchy', [item('walk', 'src/app.ts', 10)]);
    const client = await startedClient();

    expect(client.callHierarchySupport('ts')).toBe('unknown');
    const answer = await client.prepareCallHierarchy('ts', 'file:///a.ts', 10, 9);
    expect(answer.ok && answer.items).toHaveLength(1);
    expect(callsFor('textDocument/prepareCallHierarchy')).toHaveLength(1);
  });

  it('reads both capability spellings out of the initialize reply', async () => {
    h.capabilities = {
      callHierarchyProvider: true,
      typeHierarchyProvider: { workDoneProgress: true },
      semanticTokensProvider: { legend: {}, full: true },
    };
    const client = new LspClient();
    await client.startServer('ts', 'C:/proj');

    expect(client.callHierarchySupport('ts')).toBe('declared');
    expect(client.typeHierarchySupport('ts')).toBe('declared');
  });

  it('renders a named card, not a blank pane and not a spinner', async () => {
    h.failures.set('textDocument/prepareCallHierarchy', 'Method not found');
    await startedSingleton();
    const { unmount } = render(<HierarchyPanel />);

    await waitFor(() => expect(screen.getByTestId('hierarchy-panel')).toBeInTheDocument());
    await waitFor(() =>
      expect(screen.getByRole('status').textContent ?? '').toMatch(/does not support call hierarchy/i),
    );
    // Not a spinner: the loading state must be gone, not stuck beside the card.
    expect(document.querySelector('.haru-progress-dots')).toBeNull();
    // And no retry offered, because retrying cannot change the answer.
    expect(screen.queryByRole('button', { name: /retry/i })).toBeNull();
    unmount();
    cleanup();
  });
});

// ── the panel's interaction ───────────────────────────────────────────────

describe('the hierarchy panel', () => {
  it('expands a row, then navigates from it', async () => {
    const walk = item('walk', 'src/app.ts', 10);
    const boot = item('boot', 'src/boot.ts', 4);
    h.answers.set('textDocument/prepareCallHierarchy', [walk]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(boot, 22)]);
    await startedSingleton();
    render(<HierarchyPanel />);

    // The root is the symbol at the caret; nothing is expanded yet.
    await waitFor(() => expect(screen.getByText('walk')).toBeInTheDocument());
    expect(screen.queryByText('boot')).toBeNull();

    await userEvent.setup().click(screen.getByRole('button', { name: /show callers/i }));
    await waitFor(() => expect(screen.getByText('boot')).toBeInTheDocument());
    // The call site is on the row, which is what makes a caller worth reading -
    // 22 on the wire, 23 as the editor counts it.
    expect(screen.getByText(/boot\.ts:23/)).toBeInTheDocument();
    // And the level cost exactly one request.
    expect(callsFor('callHierarchy/incomingCalls')).toHaveLength(1);

    // Clicking the NAME navigates - it does not expand. The row is a link and an
    // expander, and conflating the two makes the tree unusable for either.
    await userEvent.setup().click(screen.getByText('boot'));
    await waitFor(() => expect(h.opened).toEqual(['C:/proj/src/boot.ts']));
    expect(h.jumps).toEqual([{ path: 'C:/proj/src/boot.ts', line: 5, column: 10 }]);
    // One request, still: navigating is not asking again.
    expect(callsFor('callHierarchy/incomingCalls')).toHaveLength(1);
    cleanup();
  });

  it('marks a self-recursive row and gives it no expander', async () => {
    // The panel half of the hang guard: the model refuses to expand the node, and
    // the row must not offer the control that would try.
    const recurse = item('recurse', 'src/rec.ts', 5);
    h.answers.set('textDocument/prepareCallHierarchy', [recurse]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(recurse, 7)]);
    await startedSingleton();
    render(<HierarchyPanel />);

    await waitFor(() => expect(screen.getByText('recurse')).toBeInTheDocument());
    await userEvent.setup().click(screen.getByRole('button', { name: /show callers/i }));
    await waitFor(() => expect(screen.getAllByText('recurse')).toHaveLength(2));

    // Both rows are still readable - hiding the self-reference would hide the
    // recursion - and the second has no chevron and says why.
    expect(screen.getByText('recursive')).toBeInTheDocument();
    const selfRow = document.querySelector('[data-recursive="true"]');
    expect(selfRow).not.toBeNull();
    expect(selfRow?.querySelector('button[aria-label^="Show"]')).toBeNull();
    // One request for the level, and no request was ever made for the self-row.
    expect(callsFor('callHierarchy/incomingCalls')).toHaveLength(1);
    cleanup();
  });

  it('says which direction a row would expand, and switches direction', async () => {
    const walk = item('walk', 'src/app.ts', 10);
    const paint = item('paint', 'src/paint.ts', 2);
    h.answers.set('textDocument/prepareCallHierarchy', [walk]);
    h.answers.set('callHierarchy/incomingCalls', [incoming(item('boot', 'src/boot.ts', 4), 22)]);
    h.answers.set('callHierarchy/outgoingCalls', [outgoing(paint, 11)]);
    await startedSingleton();
    render(<HierarchyPanel />);
    await waitFor(() => expect(screen.getByText('walk')).toBeInTheDocument());

    await userEvent.setup().click(screen.getByRole('button', { name: 'Callees' }));
    // Switching direction drops the expansion, so the row has to be expanded again
    // - and it now offers the direction actually in force.
    await waitFor(() => expect(screen.getByText('walk')).toBeInTheDocument());
    await userEvent.setup().click(screen.getByRole('button', { name: /show callees/i }));
    await waitFor(() => expect(callsFor('callHierarchy/outgoingCalls')).toHaveLength(1));
    // Read from `to`: a wrong field here would list nothing at all.
    await waitFor(() => expect(screen.getByText('paint')).toBeInTheDocument());
    cleanup();
  });

  it('offers the type family and asks with the type methods', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [item('walk', 'src/app.ts', 10)]);
    h.answers.set('textDocument/prepareTypeHierarchy', [item('Shape', 'src/shape.ts', 3)]);
    h.answers.set('typeHierarchy/supertypes', [item('Base', 'src/base.ts', 1)]);
    await startedSingleton();
    render(<HierarchyPanel />);
    await waitFor(() => expect(screen.getByText('walk')).toBeInTheDocument());

    await userEvent.setup().click(screen.getByRole('button', { name: 'Types' }));
    await waitFor(() => expect(screen.getByText('Shape')).toBeInTheDocument());
    await userEvent.setup().click(screen.getByRole('button', { name: /show supertypes/i }));
    await waitFor(() => expect(screen.getByText('Base')).toBeInTheDocument());
    // No call-hierarchy request was made on the way - the families are separate.
    expect(callsFor('callHierarchy/incomingCalls')).toHaveLength(0);
    cleanup();
  });

  it('picks a different root from the file outline', async () => {
    h.answers.set('textDocument/prepareCallHierarchy', [item('walk', 'src/app.ts', 10)]);
    await startedSingleton();
    h.symbols = [
      {
        name: 'paint',
        kind: 12,
        range: { start: { line: 2, character: 0 }, end: { line: 6, character: 1 } },
        selectionRange: { start: { line: 2, character: 9 }, end: { line: 2, character: 14 } },
      },
    ];
    render(<HierarchyPanel />);
    await waitFor(() => expect(screen.getByText('walk')).toBeInTheDocument());

    await userEvent.setup().click(screen.getByRole('button', { name: /pick a different symbol/i }));
    await userEvent.setup().click(screen.getByRole('option', { name: 'paint' }));
    await waitFor(() => expect(screen.getByText('paint')).toBeInTheDocument());
    // The picker's anchor disappears once the tree has a root.
    expect(screen.queryByRole('listbox')).toBeNull();
    cleanup();
  });
});

// ── the model ─────────────────────────────────────────────────────────────

describe('the hierarchy model', () => {
  it('opens each family on the direction that answers its question', () => {
    expect(defaultDirection('call')).toBe('incoming');
    expect(defaultDirection('type')).toBe('supertypes');
    expect(directionsFor('call')).toEqual(['incoming', 'outgoing']);
    expect(directionsFor('type')).toEqual(['supertypes', 'subtypes']);
  });

  it('assembles a multi-level tree from three levels of answers', () => {
    // walk() <- boot() <- main(): the shape a reviewer actually traces.
    const walk = item('walk', 'src/app.ts', 10);
    const boot = item('boot', 'src/boot.ts', 4);
    const main = item('main', 'src/main.ts', 1);

    let tree = { ...emptyTree('call' as const, 'incoming' as const), nodes: [rootNode(walk)] };
    tree = applyLevel(tree, [hierarchyKey(walk)], { ok: true, items: [incoming(boot, 22)] });
    tree = applyLevel(tree, [hierarchyKey(walk), hierarchyKey(boot)], { ok: true, items: [incoming(main, 9)] });

    const rows = flatten(tree);
    expect(rows.map((n) => `${n.depth}:${n.item.name}`)).toEqual(['0:walk', '1:boot', '2:main']);
    // The two levels that were asked are answered; the newest one has not been
    // asked yet, which is exactly the distinction `state` exists to keep.
    expect(rows.map((n) => n.state)).toEqual(['done', 'done', 'none']);
    // The call site is what makes a caller row worth reading.
    expect(rows[1].fromRanges?.[0].start.line).toBe(22);
    expect(rows[2].fromRanges?.[0].start.line).toBe(9);
    // Every level is still expandable - none of these are cycles.
    expect(rows.every((n) => isExpandable(n))).toBe(true);
    // Depth follows the path, so the cap is computed from where a node actually is.
    expect(rows.map((n) => n.depth)).toEqual([0, 1, 2]);
  });

  it('reads outgoing callees and type relations, not only callers', () => {
    const render = item('render', 'src/app.ts', 10);
    const paint = item('paint', 'src/paint.ts', 2);
    const out: ReturnType<typeof emptyTree> = { ...emptyTree('call', 'outgoing'), nodes: [rootNode(render)] };
    const tree = applyLevel(out, [hierarchyKey(render)], { ok: true, items: [outgoing(paint, 11)] });
    expect(flatten(tree).map((n) => n.item.name)).toEqual(['render', 'paint']);

    const base = item('Base', 'src/base.ts', 1);
    const derived = item('Derived', 'src/derived.ts', 7);
    const typed: ReturnType<typeof emptyTree> = { ...emptyTree('type', 'supertypes'), nodes: [rootNode(base)] };
    const supertypes = applyLevel(typed, [hierarchyKey(base)], { ok: true, items: [base] });
    // A type relation carries no call sites, and rendering one would be a lie.
    expect(supertypes.nodes[0].children.every((n) => n.fromRanges === undefined)).toBe(true);
    const subtyped = applyLevel(
      { ...emptyTree('type', 'subtypes'), nodes: [rootNode(base)] },
      [hierarchyKey(base)],
      { ok: true, items: [derived] },
    );
    expect(flatten(subtyped).map((n) => n.item.name)).toEqual(['Base', 'Derived']);
  });

  it('an empty answer is a level that is done with nothing under it', () => {
    const walk = item('walk', 'src/app.ts', 10);
    const tree = applyLevel(
      { ...emptyTree('call', 'incoming'), nodes: [rootNode(walk)] },
      [hierarchyKey(walk)],
      { ok: true, items: [] },
    );
    const root = tree.nodes[0];
    // `done`, not `none`: "asked, and there are none" is not "not asked yet".
    expect(root.state).toBe('done');
    expect(root.children).toEqual([]);
    expect(flatten(tree)).toHaveLength(1);
  });

  it('a failed level leaves the row unexpanded so a retry is one click away', () => {
    const walk = item('walk', 'src/app.ts', 10);
    const path = [hierarchyKey(walk)];
    const tree = applyLevel(
      { ...emptyTree('call', 'incoming'), nodes: [rootNode(walk)] },
      path,
      { ok: false, reason: 'failed' },
    );
    expect(tree.nodes[0].state).toBe('done');
    expect(tree.nodes[0].children).toEqual([]);
    // And a second answer still lands, because the row was never orphaned.
    const retried = applyLevel(tree, path, { ok: true, items: [incoming(item('boot', 'src/boot.ts', 4), 1)] });
    expect(flatten(retried).map((n) => n.item.name)).toEqual(['walk', 'boot']);
  });

  it('a self-recursive function is a leaf, not an infinite descent', () => {
    // The hang this exists to prevent: `incomingCalls` on `recurse` answers with
    // `recurse`, and each of those answers has the same answer.
    const recurse = item('recurse', 'src/rec.ts', 5);
    const path = [hierarchyKey(recurse)];
    const tree = applyLevel({ ...emptyTree('call', 'incoming'), nodes: [rootNode(recurse)] }, path, {
      ok: true,
      items: [incoming(recurse, 7)],
    });

    const rows = flatten(tree);
    expect(rows.map((n) => n.item.name)).toEqual(['recurse', 'recurse']);
    // The self-reference is still shown - hiding it would hide the recursion.
    expect(rows[1].recursive).toBe(true);
    // And it cannot be expanded, which is what stops the descent.
    expect(isExpandable(rows[1])).toBe(false);
    // Its call site survived, so the panel can still say where the call is.
    expect(rows[1].fromRanges?.[0].start.line).toBe(7);
  });

  it('mutual recursion (A calls B calls A) closes the same way', () => {
    const a = item('a', 'src/a.ts', 1);
    const b = item('b', 'src/b.ts', 1);
    let tree = { ...emptyTree('call', 'incoming'), nodes: [rootNode(a)] };
    tree = applyLevel(tree, [hierarchyKey(a)], { ok: true, items: [incoming(b, 3)] });
    // `a` appears again under `b`, and `a` is on the path - so it stops here.
    tree = applyLevel(tree, [hierarchyKey(a), hierarchyKey(b)], { ok: true, items: [incoming(a, 4)] });

    const rows = flatten(tree);
    expect(rows.map((n) => `${n.depth}:${n.item.name}`)).toEqual(['0:a', '1:b', '2:a']);
    expect(rows[2].recursive).toBe(true);
    expect(isExpandable(rows[2])).toBe(false);
    // `b` itself is still expandable: the guard is scoped to the path, so a symbol
    // that legitimately recurs here is not condemned everywhere it appears.
    expect(isExpandable(rows[1])).toBe(true);
  });

  it('the same symbol under two unrelated branches is expandable in both', () => {
    // A global seen-set would wrongly close this; a path-scoped guard does not.
    // `main` calls both renderers, and both call `helper` - so `helper` appears
    // twice and is a cycle in neither branch.
    const main = item('main', 'src/main.ts', 1);
    const renderA = item('renderA', 'src/a.ts', 4);
    const renderB = item('renderB', 'src/b.ts', 4);
    const helper = item('helper', 'src/helper.ts', 2);
    let tree = { ...emptyTree('call', 'outgoing'), nodes: [rootNode(main)] };
    tree = applyLevel(tree, [hierarchyKey(main)], {
      ok: true,
      items: [outgoing(renderA, 8), outgoing(renderB, 9)],
    });
    tree = applyLevel(tree, [hierarchyKey(main), hierarchyKey(renderA)], { ok: true, items: [outgoing(helper, 5)] });
    tree = applyLevel(tree, [hierarchyKey(main), hierarchyKey(renderB)], { ok: true, items: [outgoing(helper, 6)] });

    const helpers = flatten(tree).filter((n) => n.item.name === 'helper');
    expect(helpers).toHaveLength(2);
    // Neither occurrence is on its own branch's path, so neither is a cycle, and
    // `helper`'s own callers stay reachable from both.
    expect(helpers.every((n) => !n.recursive && isExpandable(n))).toBe(true);
  });

  it('the depth cap stops a deep-but-acyclic chain', () => {
    // A chain far deeper than the cap, expanded one level at a time through the
    // same `applyLevel` a click uses - so this is the real descent, not a
    // hand-built tree that happens to look deep.
    let tree = { ...emptyTree('call' as const, 'incoming' as const), nodes: [rootNode(item('n0', 'src/n0.ts', 0))] };
    let path = [hierarchyKey(tree.nodes[0].item)];
    for (let depth = 1; depth <= HIERARCHY_MAX_DEPTH + 4; depth++) {
      const child = item(`n${depth}`, `src/n${depth}.ts`, depth);
      tree = applyLevel(tree, path, { ok: true, items: [incoming(child, depth)] });
      path = [...path, hierarchyKey(child)];
    }

    const all = flatten(tree);
    const deepest = all[all.length - 1];
    expect(deepest?.depth).toBe(HIERARCHY_MAX_DEPTH);
    expect(deepest?.truncated).toBe(true);
    // Still rendered, still jumpable - the cap removes the expander, not the node.
    expect(deepest?.recursive).toBe(false);
    expect(isExpandable(deepest!)).toBe(false);
    // And the descent actually stopped there: nothing below the cap was built.
    expect(all.filter((n) => n.depth > HIERARCHY_MAX_DEPTH)).toHaveLength(0);
  });

  it('addresses a node by its path and ignores a path that does not resolve', () => {
    const walk = item('walk', 'src/app.ts', 10);
    const boot = item('boot', 'src/boot.ts', 4);
    let tree = { ...emptyTree('call', 'incoming'), nodes: [rootNode(walk)] };
    tree = applyLevel(tree, [hierarchyKey(walk)], { ok: true, items: [incoming(boot, 22)] });

    expect(nodeAt(tree.nodes, [hierarchyKey(walk)])?.item.name).toBe('walk');
    expect(nodeAt(tree.nodes, [hierarchyKey(walk), hierarchyKey(boot)])?.item.name).toBe('boot');
    expect(nodeAt(tree.nodes, ['nope'])).toBeNull();
    expect(nodeAt(tree.nodes, [])).toBeNull();
    // An answer for a node that has gone is dropped rather than grafted on.
    const orphan = applyLevel(tree, ['nope'], { ok: true, items: [incoming(boot, 1)] });
    expect(orphan.nodes).toEqual(tree.nodes);
  });

  it('collapsing and re-loading a level leave the row usable again', () => {
    const walk = item('walk', 'src/app.ts', 10);
    const boot = item('boot', 'src/boot.ts', 4);
    const path = [hierarchyKey(walk)];
    let tree = applyLevel({ ...emptyTree('call', 'incoming'), nodes: [rootNode(walk)] }, path, {
      ok: true,
      items: [incoming(boot, 22)],
    });
    expect(flatten(tree)).toHaveLength(2);

    // A second click empties it: `done` with no children, so the row stops
    // re-asking on every click.
    tree = { ...tree, nodes: markEmpty(tree.nodes, path) };
    expect(flatten(tree)).toHaveLength(1);

    tree = applyLevel(tree, path, { ok: true, items: [incoming(boot, 22)] });
    expect(flatten(tree)).toHaveLength(2);
    // And a node mid-flight is marked, which is what the row's ProgressDots reads.
    const loading = markLoading([{ ...tree.nodes[0], state: 'none' }], path);
    expect(loading[0].state).toBe('loading');
  });

  it('gives one key to one declaration, whatever it is called', () => {
    // The whole cycle guard rests on this: two mentions of the same symbol must
    // produce one key, or the self-reference looks like a new level.
    const walk = item('walk', 'src/app.ts', 10);
    expect(hierarchyKey(walk)).toBe(hierarchyKey(item('walk', 'src/app.ts', 10, { detail: 'other' })));
    expect(hierarchyKey(walk)).not.toBe(hierarchyKey(item('walk', 'src/other.ts', 10)));
  });
});