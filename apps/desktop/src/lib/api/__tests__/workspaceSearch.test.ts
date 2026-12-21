// Workspace search client: the progress reducer, the result cap, and the
// cancellation race. The reducer is pure, so the two invariants that matter —
// "only the live request may mutate" and "the cap holds" — are asserted
// directly. The controller tests drive the real event handlers, so a stale
// `haru:search-hits` chunk arriving after a supersede is proven to be dropped
// rather than reasoned about.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  DEFAULT_MAX_RESULTS,
  HARD_MAX_RESULTS,
  SearchController,
  clampMaxResults,
  groupHitsByFile,
  initialSearchState,
  nextRequestId,
  searchReducer,
  SEARCH_HITS_EVENT,
  SEARCH_PROGRESS_EVENT,
  type SearchState,
  type WsSearchHit,
  type WsSearchProgress,
} from '../workspaceSearch';

const { invokeMock, listeners } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listeners: new Map<string, Array<(e: { payload: unknown }) => void>>(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    const list = listeners.get(name) ?? [];
    list.push(cb);
    listeners.set(name, list);
    return () => {
      listeners.set(name, (listeners.get(name) ?? []).filter((h) => h !== cb));
    };
  }),
}));

const ROOT = 'C:/proj';

/** Request ids the mock backend was asked to run, in order. */
const startedIds: string[] = [];

function hit(file: string, line: number, col = 1): WsSearchHit {
  return { filePath: file, line, column: col, endColumn: col + 3, lineText: `foo${line}` };
}

function progress(over: Partial<WsSearchProgress> & { requestId: string }): WsSearchProgress {
  return {
    engine: 'ripgrep',
    filesScanned: 0,
    matches: 0,
    done: false,
    cancelled: false,
    truncated: false,
    maxResults: DEFAULT_MAX_RESULTS,
    elapsedMs: 0,
    warnings: [],
    ...over,
  };
}

function start(state: SearchState, requestId: string, maxResults?: number): SearchState {
  return searchReducer(state, {
    type: 'start',
    requestId,
    maxResults: maxResults ?? DEFAULT_MAX_RESULTS,
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  listeners.clear();
  startedIds.length = 0;
});

// -- Result cap ---------------------------------------------------------------

describe('clampMaxResults', () => {
  it('defaults an absent or nonsensical cap and clamps a huge one', () => {
    expect(clampMaxResults(undefined)).toBe(DEFAULT_MAX_RESULTS);
    expect(clampMaxResults(0)).toBe(DEFAULT_MAX_RESULTS);
    expect(clampMaxResults(-5)).toBe(DEFAULT_MAX_RESULTS);
    expect(clampMaxResults(500)).toBe(500);
    expect(clampMaxResults(10_000_000)).toBe(HARD_MAX_RESULTS);
  });

  it('raises the old hard 1000 ceiling', () => {
    // The gap this replaced: a hard 1000-result cap hid the rest of every
    // result on a real repo.
    expect(DEFAULT_MAX_RESULTS).toBeGreaterThan(1000);
  });
});

describe('result cap in the reducer', () => {
  it('keeps hits up to the cap and drops the rest, flagging truncation', () => {
    let s = start(initialSearchState, 'r1', 3);
    s = searchReducer(s, {
      type: 'hits',
      requestId: 'r1',
      hits: [hit('a.ts', 1), hit('a.ts', 2), hit('a.ts', 3), hit('a.ts', 4), hit('a.ts', 5)],
    });
    expect(s.hits).toHaveLength(3);
    expect(s.hits.map((h) => h.line)).toEqual([1, 2, 3]);
    expect(s.matches).toBe(3);
    expect(s.truncated).toBe(true);
  });

  it('is a no-op once at the cap, and never grows the array', () => {
    let s = start(initialSearchState, 'r1', 1);
    s = searchReducer(s, { type: 'hits', requestId: 'r1', hits: [hit('a.ts', 1)] });
    expect(s.truncated).toBe(false);
    const after = searchReducer(s, { type: 'hits', requestId: 'r1', hits: [hit('a.ts', 2)] });
    // No room left: state is returned by identity, truncation flips once.
    expect(after.hits).toHaveLength(1);
    expect(after.truncated).toBe(true);
    expect(searchReducer(after, { type: 'hits', requestId: 'r1', hits: [hit('a.ts', 3)] })).toBe(after);
  });

  it('clamps a cap that arrives on the start action', () => {
    const s = start(initialSearchState, 'r1', 10_000_000);
    expect(s.maxResults).toBe(HARD_MAX_RESULTS);
  });
});

// -- Progress reducer ---------------------------------------------------------

describe('searchReducer progress', () => {
  it('advances files scanned and matches as the backend reports them', () => {
    let s = start(initialSearchState, 'r1');
    s = searchReducer(s, { type: 'progress', progress: progress({ requestId: 'r1', filesScanned: 40, matches: 12 }) });
    expect(s.filesScanned).toBe(40);
    expect(s.matches).toBe(12);
    expect(s.running).toBe(true);
    expect(s.done).toBe(false);
    expect(s.engine).toBe('ripgrep');
  });

  it('marks the search finished on the terminal event', () => {
    let s = start(initialSearchState, 'r1');
    s = searchReducer(s, {
      type: 'progress',
      progress: progress({ requestId: 'r1', filesScanned: 900, matches: 250, done: true, truncated: true, elapsedMs: 812 }),
    });
    expect(s.running).toBe(false);
    expect(s.done).toBe(true);
    expect(s.truncated).toBe(true);
    expect(s.elapsedMs).toBe(812);
  });

  it('never lets the live counter shrink mid-stream, but trusts it at the end', () => {
    let s = start(initialSearchState, 'r1');
    s = searchReducer(s, { type: 'hits', requestId: 'r1', hits: [hit('a.ts', 1), hit('a.ts', 2)] });
    expect(s.matches).toBe(2);
    // A progress tick computed before the last chunk must not rewind the count.
    s = searchReducer(s, { type: 'progress', progress: progress({ requestId: 'r1', matches: 1 }) });
    expect(s.matches).toBe(2);
    // The terminal event is the backend's own tally and is authoritative.
    s = searchReducer(s, { type: 'progress', progress: progress({ requestId: 'r1', matches: 2, done: true }) });
    expect(s.matches).toBe(2);
  });

  it('records warnings and a truncated flag from the terminal event', () => {
    let s = start(initialSearchState, 'r1');
    s = searchReducer(s, {
      type: 'progress',
      progress: progress({
        requestId: 'r1',
        done: true,
        truncated: true,
        warnings: [{ kind: 'permission-denied', message: 'Access is denied.', file: 'secret.rs' }],
      }),
    });
    expect(s.warnings).toHaveLength(1);
    expect(s.warnings[0].file).toBe('secret.rs');
    expect(s.truncated).toBe(true);
  });

  it('ignores progress addressed to a different request', () => {
    const s = start(initialSearchState, 'live', 100);
    const next = searchReducer(s, { type: 'progress', progress: progress({ requestId: 'stale', matches: 999, done: true }) });
    // Identity: a superseded search cannot end or inflate the live one.
    expect(next).toBe(s);
  });

  it('ignores hits addressed to a different request', () => {
    const s = start(initialSearchState, 'live', 100);
    expect(searchReducer(s, { type: 'hits', requestId: 'stale', hits: [hit('a.ts', 1)] })).toBe(s);
  });

  it('drops the engine label of a superseded request', () => {
    const s = start(initialSearchState, 'live', 100);
    expect(searchReducer(s, { type: 'engine', requestId: 'stale', engine: 'walker' })).toBe(s);
    expect(searchReducer(s, { type: 'engine', requestId: 'live', engine: 'walker' }).engine).toBe('walker');
  });

  it('surfaces a start rejection against the live request only', () => {
    const s = start(initialSearchState, 'live', 100);
    expect(searchReducer(s, { type: 'error', requestId: 'stale', error: 'boom' })).toBe(s);
    const failed = searchReducer(s, { type: 'error', requestId: 'live', error: 'boom' });
    expect(failed.error).toBe('boom');
    expect(failed.running).toBe(false);
  });
});

// -- Cancellation racing a slow search ----------------------------------------

/** Push an event through the real Tauri listener the controller registered. */
function emit(event: string, payload: unknown): void {
  for (const cb of listeners.get(event) ?? []) cb({ payload });
}

function emitHits(requestId: string, hits: WsSearchHit[]): void {
  emit(SEARCH_HITS_EVENT, { requestId, hits });
}

function emitProgress(p: WsSearchProgress): void {
  emit(SEARCH_PROGRESS_EVENT, p);
}

/** `workspace_search_start` records the request id it was asked to run. */
function mockStart(engine: 'ripgrep' | 'walker' | 'selection' = 'ripgrep') {
  invokeMock.mockImplementation((cmd: string, args: Record<string, unknown>) => {
    if (cmd === 'workspace_search_start') {
      const requestId = String(args.requestId);
      startedIds.push(requestId);
      return Promise.resolve({ requestId, engine, maxResults: DEFAULT_MAX_RESULTS });
    }
    if (cmd === 'workspace_search_cancel') {
      return Promise.resolve({ cancelled: true, killedPid: 4242, state: 'cancel_requested' });
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

describe('SearchController', () => {
  it('discards only the superseded request\'s results when a slow search is cancelled', async () => {
    startedIds.length = 0;
    mockStart();
    const controller = new SearchController();

    // A slow search that is still streaming when the user types another char.
    await controller.start({ root: ROOT, query: 'slow' });
    const slowId = startedIds[0];
    emitHits(slowId, [hit('slow-a.ts', 1), hit('slow-b.ts', 2)]);
    expect(controller.getState().hits).toHaveLength(2);

    // The supersede cancels it, so only the newest id may mutate state.
    await controller.start({ root: ROOT, query: 'fast' });
    const fastId = startedIds[1];
    expect(fastId).not.toBe(slowId);
    expect(controller.getState().hits).toHaveLength(0);
    expect(controller.getState().running).toBe(true);

    // The old ripgrep is killed, but it can still have drained a pipe chunk
    // before dying. Those hits must not repaint the new result set.
    emitHits(slowId, [hit('slow-c.ts', 3), hit('slow-d.ts', 4)]);
    expect(controller.getState().hits).toHaveLength(0);

    // The live request's hits land.
    emitHits(fastId, [hit('fast-a.ts', 7)]);
    expect(controller.getState().hits.map((h) => h.filePath)).toEqual(['fast-a.ts']);

    // A stale *progress* tick is dropped too - it must not end the live search.
    emitProgress(progress({ requestId: slowId, matches: 99, done: true, cancelled: true }));
    expect(controller.getState().running).toBe(true);
    expect(controller.getState().cancelled).toBe(false);

    emitProgress(progress({ requestId: fastId, filesScanned: 5, matches: 1, done: true }));
    expect(controller.getState().running).toBe(false);
    expect(controller.getState().done).toBe(true);
    expect(controller.getState().hits).toHaveLength(1);

    await controller.dispose();
  });

  it('cancel() detaches locally so a late chunk is ignored even before the IPC lands', async () => {
    startedIds.length = 0;
    mockStart();
    const controller = new SearchController();
    await controller.start({ root: ROOT, query: 'x' });
    const id = startedIds[0];
    emitHits(id, [hit('a.ts', 1)]);

    const outcome = await controller.cancel();
    expect(outcome?.cancelled).toBe(true);
    const s = controller.getState();
    expect(s.running).toBe(false);
    expect(s.done).toBe(true);
    expect(s.cancelled).toBe(true);
    // The one hit that already arrived is kept - cancelling is not "clear".
    expect(s.hits).toHaveLength(1);

    // Same request id, arriving after the stop: still refused.
    emitHits(id, [hit('a.ts', 2), hit('a.ts', 3)]);
    expect(controller.getState().hits).toHaveLength(1);

    await controller.dispose();
  });

  it('cancel() is a no-op when nothing is running', async () => {
    invokeMock.mockResolvedValue({ cancelled: false, state: 'unknown' });
    const controller = new SearchController();
    expect(await controller.cancel()).toBeNull();
    await controller.dispose();
  });

  it('tolerates a cancel that races completion - the backend forgets the id', async () => {
    mockStart();
    invokeMock.mockImplementation((cmd: string, args: Record<string, unknown>) => {
      if (cmd === 'workspace_search_start') {
        const requestId = String(args.requestId);
        startedIds.push(requestId);
        return Promise.resolve({ requestId, engine: 'ripgrep', maxResults: DEFAULT_MAX_RESULTS });
      }
      if (cmd === 'workspace_search_cancel') {
        return Promise.reject('No live search for request ' + args.requestId);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const controller = new SearchController();
    await controller.start({ root: ROOT, query: 'x' });
    expect(await controller.cancel()).toBeNull();
    // Locally detached regardless: the UI must never hang on "searching".
    expect(controller.getState().running).toBe(false);
    expect(controller.getState().cancelled).toBe(true);
    await controller.dispose();
  });

  it('records a rejected start on the live request', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'workspace_search_start') return Promise.reject('not a directory');
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const controller = new SearchController();
    await expect(controller.start({ root: ROOT, query: 'x' })).rejects.toBe('not a directory');
    expect(controller.getState().error).toContain('not a directory');
    expect(controller.getState().running).toBe(false);
    await controller.dispose();
  });

  it('notifies subscribers and stops after unsubscribe', async () => {
    mockStart();
    const controller = new SearchController();
    const seen: number[] = [];
    const off = controller.subscribe((s) => seen.push(s.hits.length));
    expect(seen).toEqual([0]);
    await controller.start({ root: ROOT, query: 'x' });
    emitHits(startedIds[0], [hit('a.ts', 1)]);
    const peak = seen.length;
    off();
    emitHits(startedIds[0], [hit('a.ts', 2)]);
    expect(seen).toHaveLength(peak);
    expect(controller.getState().hits).toHaveLength(2);
    await controller.dispose();
  });

  it('hands out a unique id per request', () => {
    const a = nextRequestId();
    const b = nextRequestId();
    expect(a).not.toBe(b);
  });
});

// -- Grouping -----------------------------------------------------------------

describe('groupHitsByFile', () => {
  it('buckets hits by file in first-appearance order', () => {
    const groups = groupHitsByFile([
      hit('b.ts', 2), hit('a.ts', 1), hit('b.ts', 9),
    ]);
    expect(groups.map((g) => g.file)).toEqual(['b.ts', 'a.ts']);
    expect(groups[0].hits.map((h) => h.line)).toEqual([2, 9]);
  });
});
