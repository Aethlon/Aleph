import { describe, it, expect, beforeEach, vi } from 'vitest';

// -- Mock Tauri (global setup mocks exist; re-declare for control) -------
const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import {
  useDebugStore,
  normalizeDebugPath,
  outputKindFor,
  selectBreakpointLines,
  adapterForFile,
} from '../debugStore';
import type { DebugState } from '../debugStore';

// -- Helpers -------------------------------------------------------------

function resetState(overrides: Partial<DebugState> = {}) {
  useDebugStore.setState({
    breakpoints: {},
    session: null,
    console: [],
    variablesCache: {},
    watches: [],
    watchesBySession: {},
    inlineValues: [],
    inlineRange: null,
    unsupported: [],
    launchConfigFile: null,
    launchConfigWrite: null,
    launchContext: null,
    ...overrides,
  });
}

function seedSession(status: NonNullable<DebugState['session']>['status'] = 'running') {
  useDebugStore.setState({
    session: {
      id: 'python-abc123',
      adapterType: 'python',
      program: '/work/app.py',
      status,
      error: null,
      threads: [],
      frames: [],
      activeThreadId: null,
      frameId: null,
      scopes: [],
      launchConfig: { type: 'python', request: 'launch', program: '/work/app.py' },
      restarting: false,
    },
  });
}

const STOPPED_PAYLOAD = {
  sessionId: 'python-abc123',
  event: 'stopped',
  body: {
    haruSnapshot: {
      threads: [{ id: 1, name: 'MainThread' }],
      stackTrace: [
        {
          id: 11,
          name: 'main',
          source: { path: '/work/app.py', name: 'app.py' },
          line: 9, // backend-normalized: 0-based
          column: 0,
          endLine: 10,
          endColumn: 30,
        },
        {
          id: 12,
          name: '<module>',
          source: { path: '/work/app.py', name: 'app.py' },
          line: 0,
          column: 0,
          endLine: 0,
          endColumn: 1,
        },
      ],
    },
    body: { threadId: 1, reason: 'breakpoint' },
  },
};

// -- Breakpoints ---------------------------------------------------------

describe('DebugStore - breakpoints', () => {
  beforeEach(() => resetState());

  it('toggleBreakpoint adds an enabled entry sorted by line', () => {
    const s = useDebugStore.getState();
    s.toggleBreakpoint('/work/app.py', 5);
    s.toggleBreakpoint('/work/app.py', 2);
    expect(useDebugStore.getState().breakpoints['/work/app.py']).toEqual([
      { line: 2, enabled: true },
      { line: 5, enabled: true },
    ]);
  });

  it('toggleBreakpoint removes an existing line', () => {
    const s = useDebugStore.getState();
    s.toggleBreakpoint('/work/a.ts', 3);
    s.toggleBreakpoint('/work/a.ts', 3);
    expect(useDebugStore.getState().breakpoints['/work/a.ts']).toBeUndefined();
  });

  it('normalizes backslash paths to forward slashes', () => {
    useDebugStore.getState().toggleBreakpoint('C:\\work\\app.py', 4);
    expect(useDebugStore.getState().breakpoints['C:/work/app.py']).toEqual([
      { line: 4, enabled: true },
    ]);
    // Same key - second toggle removes.
    useDebugStore.getState().toggleBreakpoint('C:/work/app.py', 4);
    expect(useDebugStore.getState().breakpoints['C:/work/app.py']).toBeUndefined();
  });

  it('setBreakpointEnabled flips only the target line', () => {
    useDebugStore.getState().setBreakpoints('/w/x.py', [1, 2]);
    useDebugStore.getState().setBreakpointEnabled('/w/x.py', 2, false);
    expect(useDebugStore.getState().breakpoints['/w/x.py']).toEqual([
      { line: 1, enabled: true },
      { line: 2, enabled: false },
    ]);
  });

  it('clearBreakpointsFor removes the path and clearAllBreakpoints empties everything', () => {
    const s = useDebugStore.getState();
    s.setBreakpoints('/a.py', [1]);
    s.setBreakpoints('/b.py', [7, 3]);
    expect(selectBreakpointLines(useDebugStore.getState(), '/b.py')).toEqual([3, 7]);
    s.clearBreakpointsFor('/a.py');
    expect(useDebugStore.getState().breakpoints['/a.py']).toBeUndefined();
    s.clearAllBreakpoints();
    expect(useDebugStore.getState().breakpoints).toEqual({});
  });
});

// -- Persistence shape ---------------------------------------------------

describe('DebugStore - persist shape', () => {
  beforeEach(() => {
    localStorage.clear();
    resetState();
  });

  it('persists ONLY breakpoints under haru-debug-storage', async () => {
    seedSession('paused');
    useDebugStore.setState({ console: [{ kind: 'out', text: 'hi', time: 1 }] });
    useDebugStore.getState().setBreakpoints('/p/main.rs', [12]);

    // zustand persist writes asynchronously after set; flush microtasks.
    await new Promise((r) => setTimeout(r, 0));

    const raw = localStorage.getItem('haru-debug-storage');
    expect(raw).toBeTruthy();
    const parsed = JSON.parse(raw!) as { state: Record<string, unknown>; version: number };
    expect(parsed.version).toBe(1);
    expect(Object.keys(parsed.state)).toEqual(['breakpoints']);
    expect(parsed.state.breakpoints).toEqual({ '/p/main.rs': [{ line: 12, enabled: true }] });
  });
});

// -- Event reducer transitions -------------------------------------------

describe('DebugStore - onDapEvent', () => {
  beforeEach(() => resetState());

  it('ignores events for unknown/foreign sessions', () => {
    seedSession('running');
    useDebugStore.getState().onDapEvent({ ...STOPPED_PAYLOAD, sessionId: 'other-1' });
    expect(useDebugStore.getState().session?.status).toBe('running');
    expect(useDebugStore.getState().session?.frames).toHaveLength(0);
  });

  it('stopped ? paused with snapshot threads/frames and frameId of first frame', () => {
    seedSession('running');
    useDebugStore.getState().onDapEvent(STOPPED_PAYLOAD);
    const s = useDebugStore.getState();
    expect(s.session?.status).toBe('paused');
    expect(s.session?.activeThreadId).toBe(1);
    expect(s.session?.frameId).toBe(11);
    expect(s.session?.threads).toEqual([{ id: 1, name: 'MainThread' }]);
    expect(s.session?.frames).toHaveLength(2);
    expect(s.session?.frames[0].line).toBe(9); // stays 0-based
  });

  it('continued ? running and clears stale frames/frameId', () => {
    seedSession('paused');
    useDebugStore.getState().onDapEvent(STOPPED_PAYLOAD);
    useDebugStore.getState().onDapEvent({
      sessionId: 'python-abc123',
      event: 'continued',
      body: { threadId: 1 },
    });
    const s = useDebugStore.getState();
    expect(s.session?.status).toBe('running');
    expect(s.session?.frames).toEqual([]);
    expect(s.session?.frameId).toBeNull();
  });

  it('output appends console entries capped at 1000 and maps stderr to err', () => {
    seedSession('running');
    const flood = Array.from({ length: 1005 }, (_, i) => ({
      sessionId: 'python-abc123',
      event: 'output',
      body: { output: `line ${i}\n`, category: 'stdout' as string },
    }));
    for (const p of flood) useDebugStore.getState().onDapEvent(p);
    let console = useDebugStore.getState().console;
    expect(console.length).toBe(1000);
    expect(console[999].text).toBe('line 1004\n');

    useDebugStore.getState().onDapEvent({
      sessionId: 'python-abc123',
      event: 'output',
      body: { output: 'boom\n', category: 'stderr' },
    });
    console = useDebugStore.getState().console;
    expect(console[console.length - 1].kind).toBe('err');

    // telemetry is dropped entirely
    const before = console.length;
    useDebugStore.getState().onDapEvent({
      sessionId: 'python-abc123',
      event: 'output',
      body: { output: '@@telemetry', category: 'telemetry' },
    });
    expect(useDebugStore.getState().console.length).toBe(before);
  });

  it('terminated/exited ? terminated status + info console line', () => {
    seedSession('paused');
    useDebugStore.getState().onDapEvent({
      sessionId: 'python-abc123',
      event: 'terminated',
      body: {},
    });
    expect(useDebugStore.getState().session?.status).toBe('terminated');
    expect(
      useDebugStore.getState().console.some((c) => c.kind === 'info'),
    ).toBe(true);

    useDebugStore.setState({ session: { ...useDebugStore.getState()!.session!, id: 'python-abc123' } });
    useDebugStore.getState().onDapEvent({
      sessionId: 'python-abc123',
      event: 'exited',
      body: { exitCode: 2 },
    });
    expect(useDebugStore.getState().session?.status).toBe('terminated');
    expect(
      useDebugStore.getState().console.some((c) => c.text.includes('code 2')),
    ).toBe(true);
  });
});

// -- Launch --------------------------------------------------------------

describe('DebugStore - launch', () => {
  beforeEach(() => {
    resetState();
    invokeMock.mockReset();
  });

  it('happy path: starting ? running with sessionId and pushes breakpoints', async () => {
    invokeMock.mockResolvedValue({ sessionId: 'node-xyz' });
    useDebugStore.getState().setBreakpoints('/m/index.js', [0, 4]);

    const ok = await useDebugStore.getState().launch({ type: 'node', program: '/m/index.js' });
    expect(ok).toBe(true);
    const s = useDebugStore.getState();
    expect(s.session?.id).toBe('node-xyz');
    expect(s.session?.status).toBe('running');

    const calls = invokeMock.mock.calls.filter((c) => c[0] === 'dap_set_breakpoints');
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toMatchObject({ sessionId: 'node-xyz', path: '/m/index.js', lines: [0, 4] });
  });

  it('backend unavailable: launch fails gracefully into error state', async () => {
    invokeMock.mockRejectedValue(new Error('invoke failed'));
    const ok = await useDebugStore.getState().launch({ type: 'python', program: '/x.py' });
    expect(ok).toBe(false);
    const s = useDebugStore.getState();
    expect(s.session?.status).toBe('error');
    expect(s.console.some((c) => c.kind === 'err')).toBe(true);
  });
});

// -- Small pure helpers --------------------------------------------------

describe('DebugStore - helpers', () => {
  it('normalizeDebugPath converts backslashes', () => {
    expect(normalizeDebugPath('C:\\a\\b.ts')).toBe('C:/a/b.ts');
  });

  it('outputKindFor maps categories', () => {
    expect(outputKindFor('stderr')).toBe('err');
    expect(outputKindFor('stdout')).toBe('out');
    expect(outputKindFor('console')).toBe('info');
    expect(outputKindFor('telemetry')).toBeNull();
  });

  it('adapterForFile maps extensions', () => {
    expect(adapterForFile('/a/b/main.go')).toBe('delve');
    expect(adapterForFile('/a/b/App.tsx')).toBe('node');
    expect(adapterForFile('/a/b/run.py')).toBe('python');
    expect(adapterForFile('/a/b/lib.rs')).toBe('lldb');
    expect(adapterForFile('/a/b/readme.md')).toBeNull();
  });
});
