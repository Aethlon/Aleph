/**
 * Workspace search panel - the behaviours that are not visible in a unit test of
 * the reducer: the degraded-engine notice must be *said*, Stop must kill the
 * in-flight ripgrep, the two narrow scopes must reach the backend as real
 * scopes, and a replace must never land under a dirty buffer without going
 * through the editor conflict prompt.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, waitFor, fireEvent, act } from '@testing-library/react';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import type { WsSearchHit, WsSearchParams } from '../../../lib/api/workspaceSearch';

// -- Harness ------------------------------------------------------------------

const h = vi.hoisted(() => {
  const ripgrepOk = {
    ripgrep: true,
    ripgrepPath: 'C:/bin/rg.exe',
    ripgrepVersion: 'ripgrep 14.1.0',
    defaultMaxResults: 20_000,
    hardMaxResults: 50_000,
  };
  return {
  ripgrepOk,
  invoke: vi.fn(),
  listen: vi.fn(),
  listeners: new Map<string, Array<(e: { payload: unknown }) => void>>(),
  selection: null as null | { path: string; startLine: number; endLine: number; text: string },
  starts: [] as Array<{ params: WsSearchParams; requestId: string }>,
  cancels: [] as string[],
  capabilities: { ...ripgrepOk } as Record<string, unknown>,
  store: {
    dirtyFiles: [] as string[],
    slidePanelTabs: [] as Array<{ path: string; name: string; kind: string; content?: string }>,
    slidePanelActiveTab: null as string | null,
    notifications: [] as string[],
  },
  };
});

const RIPGREP_OK = h.ripgrepOk;

vi.mock('@tauri-apps/api/core', () => ({ invoke: h.invoke }));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    const list = h.listeners.get(name) ?? [];
    list.push(cb);
    h.listeners.set(name, list);
    return () => h.listeners.set(name, (h.listeners.get(name) ?? []).filter((x) => x !== cb));
  }),
}));

// Keep the real reducer + controller; stub only the Monaco read.
vi.mock('../../../lib/api/workspaceSearch', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/workspaceSearch')>();
  return { ...actual, readActiveSelection: async () => h.selection };
});

vi.mock('../../../lib/api/files', () => ({
  readFile: vi.fn(async () => 'foo\n'),
  writeFile: vi.fn(async () => {}),
}));

vi.mock('../../../store', () => {
  const useStore = ((selector?: (s: unknown) => unknown) =>
    selector ? selector(h.store) : h.store) as unknown as {
    (selector?: (s: unknown) => unknown): unknown;
    getState: () => typeof h.store & {
      openFile: (p: string) => Promise<void>;
      setSlidePanelTabContent: (p: string, c: string) => void;
      addNotification: (m: string, t: string) => void;
    };
  };
  useStore.getState = () => ({
    ...h.store,
    openFile: async () => {},
    setSlidePanelTabContent: () => {},
    addNotification: (m: string) => h.store.notifications.push(m),
  });
  return { useStore };
});

vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) => selector({ currentProject: { path: 'C:/proj' } }),
}));

vi.mock('react-virtuoso', () => {
  interface Row { key: string }
  return {
    Virtuoso: ({
      data,
      itemContent,
    }: {
      data?: Row[];
      itemContent: (index: number, row: Row) => React.ReactNode;
    }) => (
      <div data-testid="results">
        {(data ?? []).map((row, i) => (
          <div key={row.key}>{itemContent(i, row)}</div>
        ))}
      </div>
    ),
  };
});

import SearchPanel from '../SearchPanel';

const FALLBACK_REASON =
  'ripgrep (rg) was not found on PATH - search runs on the built-in walker, which is slower and does not respect .gitignore as precisely.';

function emit(event: string, payload: unknown): void {
  for (const cb of h.listeners.get(event) ?? []) cb({ payload });
}

function hit(filePath: string, line: number): WsSearchHit {
  return { filePath, line, column: 1, endColumn: 4, lineText: `foo${line}` };
}

function lastStart() {
  const s = h.starts[h.starts.length - 1];
  if (!s) throw new Error('no search was started');
  return s;
}

function replaceArgs(): { excludeGlobs?: string[]; dryRun?: boolean } {
  const calls = h.invoke.mock.calls as Array<[string, Record<string, unknown>]>;
  for (let i = calls.length - 1; i >= 0; i -= 1) {
    if (calls[i][0] !== 'workspace_replace') continue;
    return (calls[i][1] as { params: { excludeGlobs?: string[]; dryRun?: boolean } }).params;
  }
  throw new Error('workspace_replace was never invoked');
}

/** Type a query and wait out the 200 ms debounce. */
async function search(query: string): Promise<void> {
  fireEvent.change(screen.getByPlaceholderText('Search'), { target: { value: query } });
  await waitFor(() => expect(h.starts.length).toBeGreaterThan(0), { timeout: 3000 });
}

beforeEach(() => {
  h.invoke.mockReset();
  h.listeners.clear();
  h.starts.length = 0;
  h.cancels.length = 0;
  h.selection = null;
  h.listeners.clear();
  h.store.dirtyFiles = [];
  h.store.slidePanelTabs = [];
  h.store.slidePanelActiveTab = null;
  h.store.notifications.length = 0;
  h.capabilities = { ...RIPGREP_OK };
  h.invoke.mockImplementation((cmd: string, args: Record<string, unknown>) => {
    if (cmd === 'workspace_search_capabilities') return Promise.resolve(h.capabilities);
    if (cmd === 'workspace_search_start') {
      const requestId = String(args.requestId);
      h.starts.push({ params: args.params as WsSearchParams, requestId });
      return Promise.resolve({ requestId, engine: 'ripgrep', maxResults: 20_000 });
    }
    if (cmd === 'workspace_search_cancel') {
      h.cancels.push(String(args.requestId));
      return Promise.resolve({ cancelled: true, killedPid: 99, state: 'cancel_requested' });
    }
    if (cmd === 'workspace_replace') {
      return Promise.resolve({ dryRun: Boolean((args as { params: { dryRun: boolean } }).params.dryRun), totalReplacements: 3, files: [{ path: 'src/a.ts', replacements: 3 }], failed: [] });
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
});

afterEach(() => {
  globalEventBus.clear();
});

// -- Degraded engine is announced, not silent --------------------------------

describe('engine transparency', () => {
  it('says so when ripgrep is missing instead of serving slower results quietly', async () => {
    h.capabilities = {
      ripgrep: false,
      fallbackReason: FALLBACK_REASON,
      defaultMaxResults: 20_000,
      hardMaxResults: 50_000,
    };
    render(<SearchPanel />);
    expect(await screen.findByText(FALLBACK_REASON)).toBeInTheDocument();
  });

  it('stays quiet when ripgrep is available and labels the engine', async () => {
    render(<SearchPanel />);
    await screen.findByText('ripgrep');
    expect(screen.queryByText(FALLBACK_REASON)).not.toBeInTheDocument();
  });
});

// -- Cancellation -------------------------------------------------------------

describe('cancellation', () => {
  it('offers Stop while a search runs and kills the request by id', async () => {
    render(<SearchPanel />);
    await search('needle');

    const stop = screen.getByTitle('Stop this search (kills ripgrep)');
    expect(stop).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(stop);
    });
    await waitFor(() => expect(h.cancels).toHaveLength(1));
    // The id cancelled is the id the backend was asked to run.
    expect(h.cancels[0]).toBe(lastStart().requestId);
    await waitFor(() => expect(screen.queryByTitle('Stop this search (kills ripgrep)')).not.toBeInTheDocument());
  });

  it('cancels the previous request when a new search supersedes it', async () => {
    render(<SearchPanel />);
    await search('needle');
    const first = lastStart().requestId;
    await act(async () => {
      fireEvent.change(screen.getByPlaceholderText('Search'), { target: { value: 'needlex' } });
    });
    await waitFor(() => expect(h.starts).toHaveLength(2));
    expect(h.cancels).toContain(first);
  });

  it('streams hits and a live progress footer as the search runs', async () => {
    render(<SearchPanel />);
    await search('needle');
    const id = lastStart().requestId;

    await act(async () => {
      emit('haru:search-hits', { requestId: id, hits: [hit('src/a.ts', 4)] });
      emit('haru:search-progress', {
        requestId: id, engine: 'ripgrep', filesScanned: 120, matches: 1,
        done: false, cancelled: false, truncated: false, maxResults: 20_000,
        elapsedMs: 40, warnings: [],
      });
    });

    expect(await screen.findByTitle('src/a.ts')).toBeInTheDocument();
    expect(screen.getByText('120 files scanned')).toBeInTheDocument();
    expect(screen.getByText('1 match')).toBeInTheDocument();
  });

  it('drops the late hits of a superseded request', async () => {
    render(<SearchPanel />);
    await search('needle');
    const stale = lastStart().requestId;
    await act(async () => {
      fireEvent.change(screen.getByPlaceholderText('Search'), { target: { value: 'needlex' } });
    });
    await waitFor(() => expect(h.starts).toHaveLength(2));
    const live = lastStart().requestId;

    await act(async () => {
      emit('haru:search-hits', { requestId: stale, hits: [hit('stale.ts', 1)] });
      emit('haru:search-hits', { requestId: live, hits: [hit('live.ts', 2)] });
    });
    expect(screen.getByText('live.ts')).toBeInTheDocument();
    expect(screen.queryByText('stale.ts')).not.toBeInTheDocument();
  });
});

// -- Scopes -------------------------------------------------------------------

describe('search scopes', () => {
  it('searches the open editors when that scope is chosen', async () => {
    h.store.slidePanelTabs = [
      { path: 'C:/proj/src/a.ts', name: 'a.ts', kind: 'text' },
      { path: 'C:/proj/src/b.ts', name: 'b.ts', kind: 'text' },
      { path: 'view:git', name: 'git', kind: 'view' },
    ];
    render(<SearchPanel />);
    fireEvent.click(screen.getByTitle('Search the 2 open editors'));
    await search('needle');

    const scope = lastStart().params.scope as { kind: string; paths?: string[] };
    expect(scope.kind).toBe('files');
    // A `view:` tab has no text to match and must not be sent.
    expect(scope.paths).toEqual(['C:/proj/src/a.ts', 'C:/proj/src/b.ts']);
  });

  it('sends the selection with the buffer text so unsaved edits are searched', async () => {
    h.selection = { path: 'C:/proj/src/dirty.ts', startLine: 10, endLine: 20, text: 'unsaved\nfoo\n' };
    render(<SearchPanel />);
    fireEvent.click(screen.getByTitle(/Search the selection in|selected in the focused editor/));
    await search('needle');

    const scope = lastStart().params.scope as {
      kind: string; path: string; startLine: number; endLine: number; text: string;
    };
    expect(scope).toMatchObject({
      kind: 'selection',
      path: 'C:/proj/src/dirty.ts',
      startLine: 10,
      endLine: 20,
      text: 'unsaved\nfoo\n',
    });
  });

  it('falls back to the workspace and explains itself when there is no selection', async () => {
    h.selection = null;
    render(<SearchPanel />);
    fireEvent.click(screen.getByTitle(/Search the selection in|selected in the focused editor/));
    await search('needle');

    expect(lastStart().params.scope).toEqual({ kind: 'workspace' });
    expect(h.store.notifications.some((n) => n.includes('Select some text'))).toBe(true);
  });
});

// -- Replace and dirty buffers ------------------------------------------------

describe('replace and dirty buffers', () => {
  async function openReplaceWithDirtyResult(): Promise<void> {
    h.store.dirtyFiles = ['C:\\proj\\src\\a.ts'];
    render(<SearchPanel />);
    fireEvent.click(screen.getByTitle('Show replace'));
    await search('needle');
    const id = lastStart().requestId;
    await act(async () => {
      emit('haru:search-hits', { requestId: id, hits: [hit('src/a.ts', 1)] });
      emit('haru:search-progress', {
        requestId: id, engine: 'ripgrep', filesScanned: 1, matches: 1,
        done: true, cancelled: false, truncated: false, maxResults: 20_000,
        elapsedMs: 10, warnings: [],
      });
    });
    fireEvent.change(screen.getByPlaceholderText('Replace'), { target: { value: 'bar' } });
  }

  it('excludes an unsaved buffer from Replace All and says it will be skipped', async () => {
    await openReplaceWithDirtyResult();
    expect(await screen.findByText(/has unsaved edits/)).toBeInTheDocument();

    // Replace All is gated behind the explicit acknowledgement.
    const replaceAll = screen.getByTitle('Replace all occurrences');
    expect(replaceAll).toBeDisabled();

    fireEvent.click(screen.getByLabelText(/Replace in them too/));
    expect(replaceAll).not.toBeDisabled();
  });

  it('excludes a file that became dirty after the acknowledgement', async () => {
    h.store.dirtyFiles = ['C:\\proj\\src\\a.ts'];
    const { rerender } = render(<SearchPanel />);
    fireEvent.click(screen.getByTitle('Show replace'));
    await search('needle');
    const id = lastStart().requestId;
    await act(async () => {
      emit('haru:search-hits', { requestId: id, hits: [hit('src/a.ts', 1), hit('src/c.ts', 9)] });
      emit('haru:search-progress', {
        requestId: id, engine: 'ripgrep', filesScanned: 2, matches: 2,
        done: true, cancelled: false, truncated: false, maxResults: 20_000,
        elapsedMs: 10, warnings: [],
      });
    });
    fireEvent.change(screen.getByPlaceholderText('Replace'), { target: { value: 'bar' } });
    fireEvent.click(screen.getByLabelText(/Replace in them too/));
    expect(screen.getByTitle('Replace all occurrences')).not.toBeDisabled();

    // The user starts typing in another result file mid-flow: consent covered
    // `src/a.ts` only, so `src/c.ts` must be pulled back out of the write set.
    h.store.dirtyFiles = ['C:\\proj\\src\\a.ts', 'C:\\proj\\src\\c.ts'];
    rerender(<SearchPanel />);

    expect(screen.getByTitle('Replace all occurrences')).toBeDisabled();
    fireEvent.click(screen.getByLabelText(/Replace in them too/));
    await act(async () => {
      fireEvent.click(screen.getByTitle('Replace all occurrences'));
    });
    await waitFor(() => expect(replaceArgs().dryRun).toBe(true));
    expect(replaceArgs().excludeGlobs).toEqual([]);
  });

  it('hands an opted-in write to the editor conflict prompt instead of clobbering the buffer', async () => {
    const written: string[] = [];
    globalEventBus.on('agent-stream:file_changed', (p) => {
      const rec = p as { path?: string; action?: string };
      if (rec.path) written.push(`${rec.action}:${rec.path}`);
    });

    // Without the acknowledgement the button is gated, so the write set is
    // never built and the buffer cannot be touched.
    await openReplaceWithDirtyResult();
    expect(screen.getByTitle('Replace all occurrences')).toBeDisabled();

    fireEvent.click(screen.getByLabelText(/Replace in them too/));

    await act(async () => {
      fireEvent.click(screen.getByTitle('Replace all occurrences'));
    });
    // Dry run first - nothing is written yet.
    await waitFor(() => expect(replaceArgs().dryRun).toBe(true));
    // Acknowledged, so the file is in the write set and the write is announced
    // for the editor to arbitrate.
    expect(replaceArgs().excludeGlobs).toEqual([]);

    await act(async () => {
      fireEvent.click(screen.getByTitle('Confirm replace all'));
    });
    await waitFor(() => expect(replaceArgs().dryRun).toBe(false));
    // `editorHarnessSync` turns this into the existing keep-mine / use-Haru's
    // version prompt for the dirty buffer, and a silent refresh for clean ones.
    expect(written).toEqual(['agent_write:C:/proj/src/a.ts']);
  });
});
