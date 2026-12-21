// Store-level wiring for the DAP features added on top of `debugStore.ts`:
// restart (with the relaunch fallback), per-session watches, inline values and
// launch.json. The pure logic is unit-tested in `lib/dap/__tests__/*`; this file
// only asserts that the store calls the right backend command with the right
// argv and that an unsupported method degrades instead of exploding.
import { describe, it, expect, beforeEach, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));

import {
  useDebugStore,
  selectWatchesForSession,
  type DebugState,
} from '../debugStore';
import { resetDapSupportCache } from '../../lib/dap/capabilities';
import {
  HARU_LAUNCH_JSON_RELATIVE,
  launchJsonPath,
  launchJsonPathFor,
} from '../../lib/dap/launchConfig';
import { useHaruStore } from '../haruStore';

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

const LAUNCH = { type: 'python', request: 'launch' as const, program: '/w/app.py' };

function seedPaused(overrides: Partial<NonNullable<DebugState['session']>> = {}) {
  useDebugStore.setState({
    session: {
      id: 'py-1',
      adapterType: 'python',
      program: '/w/app.py',
      status: 'paused',
      error: null,
      threads: [],
      frames: [],
      activeThreadId: 1,
      frameId: 11,
      scopes: [],
      launchConfig: LAUNCH,
      restarting: false,
      ...overrides,
    },
  });
}

function callsTo(command: string) {
  return invokeMock.mock.calls.filter((c) => c[0] === command);
}

interface FakeDisk {
  files: Record<string, string>;
  dirs: string[];
  writes: string[];
}

function makeFakeDisk(initial: Record<string, string> = {}): FakeDisk {
  return { files: { ...initial }, dirs: [], writes: [] };
}

/**
 * Route the `fs_*` commands the store actually uses at an in-memory disk, so
 * a write is observable by what it did rather than by which argv it carried.
 */
function useFakeDisk(disk: FakeDisk): void {
  invokeMock.mockImplementation(async (cmd: string, a: { path: string; content?: string }) => {
    switch (cmd) {
      case 'fs_exists':
        return a.path in disk.files;
      case 'read_file':
        if (!(a.path in disk.files)) throw new Error(`ENOENT: ${a.path}`);
        return disk.files[a.path];
      case 'fs_write_file':
        disk.files[a.path] = a.content ?? '';
        disk.writes.push(a.path);
        return null;
      case 'fs_create_dir':
        disk.dirs.push(a.path);
        return null;
      default:
        return null;
    }
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  resetState();
  resetDapSupportCache();
  // The launch path resolves `${workspaceFolder}` from the current project, so
  // no project leaking between tests can change what a launch asserts on.
  useHaruStore.setState({ currentProject: null } as never);
});

// -- REPL --------------------------------------------------------------------

describe('debugStore - REPL evaluate', () => {
  it('sends context: "repl" and the paused frame', async () => {
    invokeMock.mockResolvedValue({ result: '41', type: 'int' });
    seedPaused();

    const res = await useDebugStore.getState().evaluate('x + 1', 'repl');
    expect(res).toEqual({ result: '41', type: 'int' });
    const [cmd, argv] = callsTo('dap_evaluate')[0];
    expect(cmd).toBe('dap_evaluate');
    expect(argv).toEqual({
      sessionId: 'py-1',
      expression: 'x + 1',
      frameId: 11,
      context: 'repl',
    });
  });

  it('defaults to repl context with no second argument', async () => {
    invokeMock.mockResolvedValue({ result: '1' });
    seedPaused();
    await useDebugStore.getState().evaluate('1');
    expect(callsTo('dap_evaluate')[0][1].context).toBe('repl');
  });

  it('sends frameId: null while running rather than omitting it', async () => {
    invokeMock.mockResolvedValue({ result: '1' });
    seedPaused({ status: 'running', frameId: null });
    await useDebugStore.getState().evaluate('1');
    const argv = callsTo('dap_evaluate')[0][1];
    expect(argv.frameId).toBeNull();
    expect('frameId' in argv).toBe(true);
  });

  it('writes the echoed expression and the result into the console', async () => {
    invokeMock.mockResolvedValue({ result: '41', type: 'int' });
    seedPaused();
    await useDebugStore.getState().evaluate('x + 1');
    const kinds = useDebugStore.getState().console.map((c) => [c.kind, c.text]);
    expect(kinds).toContainEqual(['repl', 'x + 1']);
    expect(kinds).toContainEqual(['out', '41 (int)']);
  });

  it('clips a huge result in the console but returns it intact to the caller', async () => {
    const huge = 'z'.repeat(9000);
    invokeMock.mockResolvedValue({ result: huge });
    seedPaused();
    const res = await useDebugStore.getState().evaluate('huge');
    expect(res?.result).toHaveLength(9000);
    const out = useDebugStore.getState().console.find((c) => c.kind === 'out')!;
    expect(out.text.length).toBeLessThan(9000);
    expect(out.text.endsWith('…')).toBe(true);
  });

  it('refuses without a session and says why', async () => {
    const res = await useDebugStore.getState().evaluate('x');
    expect(res).toBeNull();
    expect(callsTo('dap_evaluate')).toHaveLength(0);
    expect(useDebugStore.getState().console.some((c) => c.kind === 'err')).toBe(true);
  });
});

// -- Watches -----------------------------------------------------------------

describe('debugStore - watch expressions', () => {
  it('evaluates every watch with context: "watch" and never with "repl"', async () => {
    invokeMock.mockResolvedValue({ result: '10' });
    seedPaused();
    const s = useDebugStore.getState();
    s.addWatch('a');
    s.addWatch('b');
    await new Promise((r) => setTimeout(r, 0));

    const argv = callsTo('dap_evaluate').map((c) => c[1]);
    // addWatch re-evaluates the whole list, so the count grows; what matters
    // is that no evaluation ever goes out as a repl request.
    expect(argv.length).toBeGreaterThanOrEqual(2);
    expect(argv.every((a) => a.context === 'watch')).toBe(true);
    expect(useDebugStore.getState().watches.map((w) => w.result)).toEqual(['10', '10']);
  });

  it('does not put watch evaluations into the console', async () => {
    invokeMock.mockResolvedValue({ result: '10' });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));
    expect(useDebugStore.getState().console).toEqual([]);
  });

  it('keeps a per-session slice, so a new session does not inherit rows', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_launch') return { sessionId: 'py-2' };
      return { result: '1' };
    });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));
    expect(useDebugStore.getState().watches).toHaveLength(1);

    // Going through the real launch path: the new session id arrives, and
    // py-2 gets its OWN (empty) slice - the dead session's rows stay parked.
    await useDebugStore.getState().launch({ ...LAUNCH });
    expect(useDebugStore.getState().session?.id).toBe('py-2');
    expect(useDebugStore.getState().watches).toEqual([]);
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-1')).toHaveLength(1);
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-2')).toEqual([]);
  });

  it('adopts watches that were added before any session existed', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_launch') return { sessionId: 'py-3' };
      return { result: '1' };
    });
    // No session at all: `addWatch` writes the flat list only.
    resetState();
    useDebugStore.getState().addWatch('a');
    expect(useDebugStore.getState().session).toBeNull();

    await useDebugStore.getState().launch({ ...LAUNCH });
    expect(useDebugStore.getState().watches.map((w) => w.expression)).toEqual(['a']);
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-3')).toHaveLength(1);
  });

  it('restart carries the watch rows onto the relaunched session', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_restart') throw 'Command dap_restart not found';
      if (cmd === 'dap_launch') return { sessionId: 'py-9' };
      return { result: '1' };
    });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));

    await useDebugStore.getState().restart();
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-9').map((w) => w.expression)).toEqual(['a']);
    // Results are not carried: they belonged to the old frame.
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-9')[0].result).toBeUndefined();
  });

  it('editWatch rewrites the expression and re-evaluates', async () => {
    invokeMock.mockResolvedValue({ result: '5' });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));
    invokeMock.mockClear();

    const id = useDebugStore.getState().watches[0].id;
    expect(useDebugStore.getState().editWatch(id, ' a + 1 ')).toBe('ok');
    await new Promise((r) => setTimeout(r, 0));
    expect(useDebugStore.getState().watches[0].expression).toBe('a + 1');
    expect(callsTo('dap_evaluate')[0][1].expression).toBe('a + 1');
  });

  it('editWatch refuses an empty expression and an unknown id', () => {
    seedPaused();
    useDebugStore.getState().addWatch('a');
    const id = useDebugStore.getState().watches[0].id;
    expect(useDebugStore.getState().editWatch(id, '  ')).toBe('empty');
    expect(useDebugStore.getState().editWatch('nope', 'x')).toBe('not-found');
    expect(useDebugStore.getState().watches.map((w) => w.expression)).toEqual(['a']);
  });

  it('setWatchValue degrades when the backend has no setExpression', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_set_expression') throw 'Command dap_set_expression not found';
      return { result: '1' };
    });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));
    invokeMock.mockClear();

    const id = useDebugStore.getState().watches[0].id;
    const ok = await useDebugStore.getState().setWatchValue(id, '99');
    expect(ok).toBe(false);
    expect(callsTo('dap_set_expression')[0][1]).toEqual({
      sessionId: 'py-1',
      expression: 'a',
      value: '99',
      frameId: 11,
      context: 'watch',
    });
    // Marked once, explained in the console, and the row keeps its value.
    expect(useDebugStore.getState().isUnsupported('setExpression')).toBe(true);
    expect(useDebugStore.getState().unsupported).toContain('setExpression');
    expect(useDebugStore.getState().console.some((c) => c.kind === 'err')).toBe(false);
  });

  it('a genuine setExpression failure is reported as an error, not as unsupported', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_set_expression') throw new Error('NameError: name a is not defined');
      return { result: '1' };
    });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));
    const id = useDebugStore.getState().watches[0].id;

    expect(await useDebugStore.getState().setWatchValue(id, '99')).toBe(false);
    expect(useDebugStore.getState().isUnsupported('setExpression')).toBe(false);
    expect(useDebugStore.getState().console.some((c) => c.kind === 'err')).toBe(true);
  });
});

// -- Inline values -----------------------------------------------------------

describe('debugStore - inline values', () => {
  const LINES = ['total = 0', 'print(total)'];

  function seedWithScopes() {
    seedPaused({
      scopes: [
        { name: 'Locals', variablesReference: 10, expensive: false },
        { name: 'Expensive', variablesReference: 11, expensive: true },
      ],
    });
    useDebugStore.setState({
      variablesCache: {
        10: [{ name: 'total', value: '7', type: 'int', variablesReference: 0, evaluateName: 'total' }],
        11: [{ name: 'total', value: 'EXPENSIVE', variablesReference: 0 }],
      },
    });
  }

  it('maps the frame’s variables onto the visible lines', async () => {
    seedWithScopes();
    const values = await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES);
    expect(values).toHaveLength(1);
    expect(values[0]).toMatchObject({ line: 1, name: 'total', value: '7', frameId: 11 });
    expect(useDebugStore.getState().inlineValues).toEqual(values);
    expect(useDebugStore.getState().inlineRange).toEqual({ startLine: 0, endLine: 1 });
  });

  it('skips expensive scopes - expanding them to decorate a gutter is the point of the flag', async () => {
    seedWithScopes();
    const values = await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES);
    expect(values.every((v) => v.value !== 'EXPENSIVE')).toBe(true);
  });

  it('returns [] and issues no request when nothing is paused', async () => {
    seedPaused({ status: 'running', frameId: null });
    expect(await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES)).toEqual([]);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('clears the previous frame’s values on continue', async () => {
    seedWithScopes();
    await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES);
    useDebugStore.getState().onDapEvent({ sessionId: 'py-1', event: 'continued', body: {} });
    expect(useDebugStore.getState().inlineValues).toEqual([]);
    expect(useDebugStore.getState().inlineRange).toBeNull();
  });

  it('setInlineValue sends the evaluateName as the setExpression target', async () => {
    seedWithScopes();
    await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES);
    invokeMock.mockClear();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_set_expression') return { result: '9' };
      if (cmd === 'dap_scopes') return [];
      return null;
    });

    expect(await useDebugStore.getState().setInlineValue(1, 'total', '9')).toBe(true);
    expect(callsTo('dap_set_expression')[0][1]).toMatchObject({
      expression: 'total',
      value: '9',
      frameId: 11,
      context: 'watch',
    });
  });

  it('setInlineValue for an unknown token does nothing', async () => {
    seedWithScopes();
    invokeMock.mockClear();
    expect(await useDebugStore.getState().setInlineValue(99, 'nope', '1')).toBe(false);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('setInlineValue degrades when the backend has no setExpression', async () => {
    seedWithScopes();
    await useDebugStore.getState().getInlineValues({ startLine: 0, endLine: 1 }, LINES);
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_set_expression') throw 'Command dap_set_expression not found';
      return null;
    });
    expect(await useDebugStore.getState().setInlineValue(1, 'total', '9')).toBe(false);
    expect(useDebugStore.getState().isUnsupported('setExpression')).toBe(true);
  });
});

// -- Restart -----------------------------------------------------------------

describe('debugStore - restart', () => {
  it('uses the DAP restart request when the backend has it', async () => {
    invokeMock.mockResolvedValue(null);
    seedPaused();
    expect(await useDebugStore.getState().restart()).toBe(true);
    expect(callsTo('dap_restart')).toHaveLength(1);
    expect(callsTo('dap_launch')).toHaveLength(0);
    expect(useDebugStore.getState().session?.restarting).toBe(false);
  });

  it('falls back to a relaunch when there is no restart request', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_restart') throw 'Command dap_restart not found';
      if (cmd === 'dap_launch') return { sessionId: 'py-2' };
      return null;
    });
    seedPaused();

    expect(await useDebugStore.getState().restart()).toBe(true);
    expect(callsTo('dap_restart')).toHaveLength(1);
    // The same configuration is re-launched, and the breakpoints are replayed.
    const launchArg = callsTo('dap_launch')[0][1].configJson;
    expect(JSON.parse(launchArg)).toEqual(LAUNCH);
    expect(useDebugStore.getState().session?.id).toBe('py-2');
    expect(useDebugStore.getState().isUnsupported('restart')).toBe(true);
  });

  it('replays breakpoints into the relaunched session', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_restart') throw 'Command dap_restart not found';
      if (cmd === 'dap_launch') return { sessionId: 'py-2' };
      return [];
    });
    seedPaused();
    useDebugStore.getState().setBreakpoints('/w/app.py', [3, 7]);
    invokeMock.mockClear();

    await useDebugStore.getState().restart();
    expect(callsTo('dap_set_breakpoints')[0][1]).toMatchObject({
      sessionId: 'py-2',
      path: '/w/app.py',
      lines: [3, 7],
    });
  });

  it('a genuine restart failure is an error, not a silent relaunch', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'dap_restart') throw new Error('DAP request timed out');
      return null;
    });
    seedPaused();
    expect(await useDebugStore.getState().restart()).toBe(false);
    expect(callsTo('dap_launch')).toHaveLength(0);
    expect(useDebugStore.getState().console.some((c) => c.kind === 'err')).toBe(true);
    expect(useDebugStore.getState().isUnsupported('restart')).toBe(false);
  });

  it('refuses when the launch configuration is unknown', async () => {
    seedPaused({ launchConfig: null });
    expect(await useDebugStore.getState().restart()).toBe(false);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('does not start a second restart while one is in flight', async () => {
    const resolvers: (() => void)[] = [];
    invokeMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvers.push(() => resolve(null));
        }),
    );
    seedPaused();
    const first = useDebugStore.getState().restart();
    await new Promise((r) => setTimeout(r, 0));
    const second = await useDebugStore.getState().restart();
    expect(second).toBe(false);
    for (const release of resolvers) release();
    await first;
  });
});

// -- disconnect / terminate semantics ----------------------------------------

describe('debugStore - disconnect semantics', () => {
  it('stop terminates the debuggee', async () => {
    invokeMock.mockResolvedValue(null);
    seedPaused();
    await useDebugStore.getState().stop();
    expect(callsTo('dap_disconnect')[0][1]).toEqual({ sessionId: 'py-1', terminate: true });
    expect(useDebugStore.getState().session?.status).toBe('terminated');
  });

  it('detach asks the adapter to leave the debuggee running', async () => {
    invokeMock.mockResolvedValue(null);
    seedPaused();
    await useDebugStore.getState().detach();
    expect(callsTo('dap_disconnect')[0][1]).toEqual({ sessionId: 'py-1', terminate: false });
  });

  it('a dead transport still leaves the client in a terminated state', async () => {
    invokeMock.mockRejectedValue('DAP session not found');
    seedPaused();
    await useDebugStore.getState().stop();
    expect(useDebugStore.getState().session?.status).toBe('terminated');
  });

  it('disconnect parks the watches under the dead session instead of losing them', async () => {
    invokeMock.mockResolvedValue({ result: '1' });
    seedPaused();
    useDebugStore.getState().addWatch('a');
    await new Promise((r) => setTimeout(r, 0));

    invokeMock.mockClear();
    await useDebugStore.getState().stop();
    expect(useDebugStore.getState().watches).toEqual([]);
    expect(selectWatchesForSession(useDebugStore.getState(), 'py-1').map((w) => w.expression)).toEqual(['a']);
  });
});

// -- launch.json -------------------------------------------------------------

describe('debugStore - launch configuration file', () => {
  it('reads the project launch.json through the fs_* commands', async () => {
    invokeMock.mockImplementation(async (cmd: string, a: { path: string }) => {
      if (cmd === 'fs_exists') return a.path.endsWith('launch.json');
      if (cmd === 'read_file') return '{"version":0,"configurations":[{"type":"python","name":"Mine"}]}';
      return null;
    });
    const file = await useDebugStore.getState().loadLaunchConfig('/w/proj');
    expect(file?.exists).toBe(true);
    expect(file?.configs[0].name).toBe('Mine');
    expect(callsTo('fs_exists')[0][1].path).toBe(launchJsonPath('/w/proj'));
  });

  it('synthesises a default, and writes nothing, when there is no launch.json', async () => {
    invokeMock.mockResolvedValue(false);
    const file = await useDebugStore.getState().loadLaunchConfig('/w/proj');
    expect(file?.exists).toBe(false);
    expect(file?.synthesized).toBe(true);
    expect(file?.configs).toHaveLength(1);
    expect(callsTo('fs_write_file')).toHaveLength(0);
  });

  it('refuses to overwrite an existing launch.json and reports the refusal', async () => {
    const disk = makeFakeDisk({
      [launchJsonPath('/w/proj')]: '{"version":0,"configurations":[]}',
    });
    useFakeDisk(disk);

    const res = await useDebugStore.getState().saveLaunchConfig('/w/proj', {
      type: 'python',
      name: 'Haru',
    });
    expect(res.ok).toBe(false);
    expect(res.refusal).toBe('exists');
    expect(disk.writes).toEqual([]);
    expect(disk.files[launchJsonPath('/w/proj')]).toBe('{"version":0,"configurations":[]}');
    expect(useDebugStore.getState().launchConfigWrite?.refusal).toBe('exists');
  });

  it('with force, copies the exact previous bytes to a backup before writing', async () => {
    const original = '{\n  // mine\n  "version": 0,\n  "configurations": []\n}\n';
    const disk = makeFakeDisk({ [launchJsonPath('/w/proj')]: original });
    useFakeDisk(disk);

    const res = await useDebugStore.getState().saveLaunchConfig(
      '/w/proj',
      { type: 'python', name: 'Haru' },
      { force: true },
    );
    expect(res.ok).toBe(true);
    expect(res.backupPath).toBe(`${launchJsonPath('/w/proj')}.haru-backup`);
    // The backup was written first, byte for byte.
    expect(disk.writes[0]).toBe(res.backupPath);
    expect(disk.files[res.backupPath!]).toBe(original);
  });

  it('creates .vscode and the file when none exists, then re-reads it', async () => {
    const disk = makeFakeDisk();
    useFakeDisk(disk);

    const res = await useDebugStore.getState().saveLaunchConfig('/w/proj', {
      type: 'python',
      name: 'Haru',
    });
    expect(res.ok).toBe(true);
    expect(res.created).toBe(true);
    expect(disk.dirs).toEqual([launchJsonPath('/w/proj').replace(/[\\/]launch\.json$/, '')]);
    expect(disk.files[launchJsonPath('/w/proj')]).toContain('"Haru"');
    // The store re-reads what is now on disk, so the UI cannot show a stale view.
    expect(useDebugStore.getState().launchConfigFile?.exists).toBe(true);
    expect(useDebugStore.getState().launchConfigFile?.configs[0].name).toBe('Haru');
  });

  it('a read failure is reported on the file, not thrown', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'fs_exists') return true;
      if (cmd === 'read_file') throw new Error('EACCES');
      return null;
    });
    const file = await useDebugStore.getState().loadLaunchConfig('/w/proj');
    expect(file?.valid).toBe(false);
    expect(file?.error).toContain('EACCES');
  });

  it('falls back to .haru/launch.json, and writes back into that same file', async () => {
    // The bug this guards: saving after reading a .haru file used to create a
    // second, near-empty .vscode/launch.json beside it.
    const haruPath = launchJsonPathFor('/w/proj', HARU_LAUNCH_JSON_RELATIVE);
    const disk = makeFakeDisk({ [haruPath]: '{"version":0,"configurations":[]}' });
    useFakeDisk(disk);

    const file = await useDebugStore.getState().loadLaunchConfig('/w/proj');
    expect(file?.path).toBe(haruPath);

    const res = await useDebugStore.getState().saveLaunchConfig(
      '/w/proj',
      { type: 'python', name: 'Haru' },
      // `force` because the .haru file already exists: the refusal path is a
      // separate contract, and what is under test here is WHICH file is written.
      { force: true },
    );
    expect(res.ok).toBe(true);
    expect(res.path).toBe(haruPath);
    expect(disk.files[launchJsonPath('/w/proj')]).toBeUndefined();
    expect(disk.files[haruPath]).toContain('Haru');
  });

  it('compounds and inputs survive a save (the silent data-loss regression)', async () => {
    // `writeLaunchConfigFile` used to call `serializeLaunchConfig(configs,
    // version)` with no `rest`, deleting every top-level key it did not own on
    // every write while its own doc comment claimed they round-tripped.
    const original = JSON.stringify({
      version: 0,
      configurations: [{ type: 'python', name: 'Mine' }],
      compounds: [{ name: 'all', configurations: ['Mine'] }],
      inputs: [{ id: 'pick', type: 'promptString' }],
      notes: 'keep me',
    });
    const disk = makeFakeDisk({ [launchJsonPath('/w/proj')]: original });
    useFakeDisk(disk);

    const res = await useDebugStore.getState().saveLaunchConfig(
      '/w/proj',
      { type: 'python', name: 'Mine', program: 'new.py' },
      { force: true },
    );
    expect(res.ok).toBe(true);

    const written = JSON.parse(disk.files[res.path]) as Record<string, unknown>;
    expect(written.compounds).toEqual([{ name: 'all', configurations: ['Mine'] }]);
    expect(written.inputs).toEqual([{ id: 'pick', type: 'promptString' }]);
    expect(written.notes).toBe('keep me');
  });
});

// -- ${...} substitution on the launch path ----------------------------------

describe('debugStore - launch resolves ${...} tokens', () => {
  it('expands workspaceFolder/cwd before the config reaches the backend', async () => {
    // The backend forwards the configuration verbatim (`#[serde(flatten)]
    // extra`, backend/src/dap/mod.rs:183-184), so a literal
    // `cwd: "${workspaceFolder}"` was the debuggee’s working directory.
    invokeMock.mockResolvedValue({ sessionId: 'py-1' });
    useHaruStore.setState({ currentProject: { path: '/w/my project' } as never });
    useDebugStore.getState().setLaunchContext({ workspaceFolder: '/w/my project' });

    await useDebugStore.getState().launch({
      type: 'python',
      name: 'Debug app.py',
      program: '${workspaceFolder}/src/app.py',
      cwd: '${workspaceFolder}',
      args: ['--root', '${cwd}/pkg'],
      env: { ROOT: '${workspaceFolder}' },
    });

    const sent = JSON.parse(
      (callsTo('dap_launch')[0][1] as { configJson: string }).configJson,
    ) as Record<string, unknown>;
    expect(sent.program).toBe('/w/my project/src/app.py');
    expect(sent.cwd).toBe('/w/my project');
    expect(sent.args).toEqual(['--root', '/w/my project/pkg']);
    expect(sent.env).toEqual({ ROOT: '/w/my project' });
    // The name stays a label: it is the picker's row text and the merge key.
    expect(sent.name).toBe('Debug app.py');
  });

  it('leaves an unknown token untouched rather than blanking it', async () => {
    invokeMock.mockResolvedValue({ sessionId: 'py-1' });
    useDebugStore.getState().setLaunchContext({ workspaceFolder: '/w/p' });

    await useDebugStore.getState().launch({
      type: 'python',
      args: ['--flag', '${unknownToken}'],
    });
    const sent = JSON.parse(
      (callsTo('dap_launch')[0][1] as { configJson: string }).configJson,
    ) as Record<string, unknown>;
    expect(sent.args).toEqual(['--flag', '${unknownToken}']);
  });

  it('resolves a config with no tokens at all unchanged', async () => {
    invokeMock.mockResolvedValue({ sessionId: 'py-1' });
    await useDebugStore.getState().launch({ type: 'python', program: '/w/x.py', port: 5678 });
    const sent = JSON.parse(
      (callsTo('dap_launch')[0][1] as { configJson: string }).configJson,
    ) as Record<string, unknown>;
    expect(sent.program).toBe('/w/x.py');
    expect(sent.port).toBe(5678);
  });
});
