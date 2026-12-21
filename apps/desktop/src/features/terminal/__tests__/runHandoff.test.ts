// The run / debug handoff seam.
//
// Two things here are load-bearing and easy to get wrong:
//
//   1. the command must be typed into a VISIBLE shell, never spawned through
//      `crate::proc::hidden_cmd` - a task the user cannot see, scroll or Ctrl-C
//      is a background process pretending to be a terminal;
//   2. it must land in the tab this call OPENED. A store handle captured before
//      an `await` is a stale snapshot (see the fixture below), so the id has to
//      be read back afterwards;
//   3. attaching a debug session to a pane must be conservative. A chip on the
//      WRONG shell is worse than no chip, so every ambiguous case returns null.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';

const h = vi.hoisted(() => {
  type Tab = { id: string; cwd: string; title: string };
  type State = {
    currentDir: string;
    activeTerminalTabId: string | null;
    terminalTabs: Tab[];
    createTerminalTab: (cwd?: string, title?: string) => Promise<void>;
    addNotification: (message: string, tone?: string) => void;
    setTerminalSearch: (query: string) => void;
  };

  // A real zustand store REPLACES the state object on every `set`, so a handle
  // captured before an `await` is a snapshot no later `set` can reach. This cell
  // models exactly that: `setState` swaps the object and nothing mutates the
  // current one in place. An earlier fixture mutated one long-lived object, which
  // made `getState()` hand back the same reference forever - so the stale-read
  // bug below passed as green.
  let current: State;
  const cell = {
    read: (): State => current,
    set: (patch: Partial<State>): void => {
      current = { ...current, ...patch };
    },
  };

  const ptys = new Map<string, string>();
  // One identity per mock for the whole file: `resetStore` rebuilds the state
  // OBJECT, never the members, so a test can still assert on `h.addNotification`.
  const addNotification = vi.fn();
  const setTerminalSearch = vi.fn();
  const createTerminalTab = vi.fn(async (cwd?: string, title?: string) => {
    const id = `term-${cell.read().terminalTabs.length + 1}`;
    cell.set({
      terminalTabs: [...cell.read().terminalTabs, { id, cwd: cwd ?? '', title: title ?? '' }],
      activeTerminalTabId: id,
    });
    ptys.set(id, `pty-${id}`);
  });

  return {
    ptys,
    write: vi.fn().mockResolvedValue(undefined),
    createTerminalTab,
    addNotification,
    setTerminalSearch,
    /** Fresh object identity per call, like a store that has never been `set`. */
    resetStore: (): void => {
      current = {
        currentDir: 'C:/dev/haru',
        activeTerminalTabId: null,
        terminalTabs: [],
        createTerminalTab,
        addNotification,
        setTerminalSearch,
      };
    },
    setState: cell.set,
    get state(): State {
      return cell.read();
    },
  };
});

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));

vi.mock('../../../lib/api/sessions', () => ({
  terminalWrite: h.write,
  terminalKill: vi.fn(),
}));

vi.mock('../../../store', () => ({
  useStore: Object.assign(
    (selector: (s: unknown) => unknown) => selector(h.state),
    { getState: () => h.state },
  ),
}));

vi.mock('../../../store/terminalStore', () => ({
  stageTerminalEnv: vi.fn(),
}));

vi.mock('../sessionPersistence', () => ({
  terminalPtyForTab: (tabId: string) => h.ptys.get(tabId) ?? null,
  registerTerminalPty: vi.fn(),
  unregisterTerminalPty: vi.fn(),
}));

import {
  RUN_REQUEST_EVENT,
  _resetRunHandoff,
  allDebugLinks,
  allRuns,
  clearDebugSession,
  clearRun,
  debugLinkForTab,
  installRunHandoffListeners,
  linkDebugSession,
  matchDebugLink,
  reportDebugSession,
  requestTerminalRun,
  runForTab,
  runTaskInTerminal,
  subscribeDebugLinks,
  waitForTerminalPty,
  type DebugSessionLink,
  type LinkCandidate,
} from '../runHandoff';

const link = (over: Partial<DebugSessionLink> = {}): DebugSessionLink => ({
  sessionId: 's1',
  name: 'Debug app.py',
  program: 'C:/dev/haru/app.py',
  status: 'running',
  ...over,
});

const candidates = (...rows: Array<[string, string, string?]>): LinkCandidate[] =>
  rows.map(([tabId, cwd, command]) => ({ tabId, cwd, command }));

beforeEach(() => {
  _resetRunHandoff();
  h.ptys.clear();
  h.resetStore();
  h.write.mockClear();
  h.createTerminalTab.mockClear();
  h.addNotification.mockClear();
  // `createTerminalTab`'s own implementation already brings the shell up
  // (`ptys.set(id, 'pty-' + id)`), so the handoff is never left waiting.
});

afterEach(() => {
  _resetRunHandoff();
});

describe('matchDebugLink', () => {
  it('trusts an explicit tabId that exists', () => {
    expect(matchDebugLink(link({ tabId: 'b' }), candidates(['a', 'C:/x'], ['b', 'C:/y']))).toBe('b');
  });

  it('ignores a tabId that no longer exists, and falls through to the evidence', () => {
    // Nothing here can be identified, so the honest answer is no pane.
    expect(matchDebugLink(link({ tabId: 'ghost' }), candidates(['a', 'C:/x']))).toBeNull();
  });

  it('matches the one pane running the program, through its interpreter', () => {
    // `python app.py` is how you actually launch a Python program; matching
    // only the first word would never find the pane.
    const match = matchDebugLink(
      link(),
      candidates(['a', 'C:/dev/haru', 'pytest -q'], ['b', 'C:/dev/haru', 'python app.py']),
    );
    expect(match).toBe('b');
  });

  it('recognises a Windows executable name', () => {
    const match = matchDebugLink(
      link({ program: 'C:/dev/haru/target/debug/server' }),
      candidates(['a', 'C:/x', 'cargo run'], ['b', 'C:/y', 'target\\debug\\server.exe']),
    );
    expect(match).toBe('b');
  });

  it('refuses when two panes could be it - a wrong chip is worse than none', () => {
    expect(
      matchDebugLink(link(), candidates(['a', 'C:/x', 'python app.py'], ['b', 'C:/x', 'python app.py'])),
    ).toBeNull();
  });

  it('falls back to the one pane in the program’s directory', () => {
    const match = matchDebugLink(
      link({ program: 'C:/dev/haru/scripts/run.py' }),
      candidates(['a', 'C:/elsewhere'], ['b', 'C:/dev/haru/scripts']),
    );
    expect(match).toBe('b');
  });

  it('returns null when nothing matches at all', () => {
    expect(matchDebugLink(link(), candidates(['a', 'C:/nowhere']))).toBeNull();
    expect(matchDebugLink(link(), [])).toBeNull();
  });

  it('compares paths the way Windows and Unix both write them', () => {
    const match = matchDebugLink(
      link({ program: 'C:\\dev\\haru\\app.py' }),
      candidates(['a', 'c:/dev/haru']),
    );
    expect(match).toBe('a');
  });
});

describe('the debug link registry', () => {
  it('publishes, finds by tab, and notifies', () => {
    const seen: number[] = [];
    const off = subscribeDebugLinks(() => seen.push(1));
    linkDebugSession(link({ tabId: 'a' }));
    expect(allDebugLinks()).toHaveLength(1);
    expect(debugLinkForTab('a')?.sessionId).toBe('s1');
    expect(debugLinkForTab('b')).toBeNull();
    expect(seen).toHaveLength(1);
    off();
  });

  it('clears a finished session', () => {
    linkDebugSession(link({ tabId: 'a' }));
    clearDebugSession('s1');
    expect(allDebugLinks()).toEqual([]);
    expect(debugLinkForTab('a')).toBeNull();
  });

  it('ignores a link with no session id', () => {
    linkDebugSession({ sessionId: '', name: 'x', program: 'y', status: 'running' });
    expect(allDebugLinks()).toEqual([]);
  });
});

describe('waitForTerminalPty', () => {
  it('resolves immediately when the shell is already up', async () => {
    h.ptys.set('t1', 'pty-1');
    await expect(waitForTerminalPty('t1', 50)).resolves.toBe('pty-1');
  });

  it('times out rather than hanging when the shell never starts', async () => {
    await expect(waitForTerminalPty('nope', 30)).resolves.toBeNull();
  });
});

describe('runTaskInTerminal', () => {
  it('opens a terminal and types the command into it', async () => {
    const result = await runTaskInTerminal({ command: 'cargo check', cwd: 'C:/dev/haru/backend' });
    expect(result.dispatched).toBe(true);
    expect(h.createTerminalTab).toHaveBeenCalledWith('C:/dev/haru/backend', 'cargo', undefined);
    // The trailing CR is what submits the line; without it the command is typed
    // and never runs.
    expect(h.write).toHaveBeenCalledWith(`pty-${result.run.tabId}`, 'cargo check\r');
  });

  it('types into the tab it just opened, not the one that was active before', async () => {
    // The regression this file's fixture exists for. `createTerminalTab` writes
    // through zustand's `set`, which REPLACES the state object, so the handle
    // `runTaskInTerminal` captured before the await still reports the PREVIOUS
    // tab as active. Reading `activeTerminalTabId` off that handle typed every
    // "run this" into the wrong shell and left the new tab sitting empty.
    h.setState({
      terminalTabs: [{ id: 'term-1', cwd: 'C:/dev/haru', title: 'pwsh' }],
      activeTerminalTabId: 'term-1',
    });
    h.ptys.set('term-1', 'pty-term-1');

    const result = await runTaskInTerminal({ command: 'npm run build', cwd: 'C:/dev/haru/frontend' });

    expect(result.dispatched).toBe(true);
    expect(result.run.tabId).toBe('term-2');
    expect(h.write).toHaveBeenCalledTimes(1);
    expect(h.write).toHaveBeenCalledWith('pty-term-2', 'npm run build\r');
    // And the pane that was already open is untouched.
    expect(h.write).not.toHaveBeenCalledWith('pty-term-1', expect.anything());
    expect(runForTab('term-2')?.command).toBe('npm run build');
    expect(runForTab('term-1')).toBeNull();
  });

  it('still opens a pane when there was no terminal to be stale', async () => {
    // The same bug with no previous tab read as "the terminal could not be
    // opened": the tab was created and the task reported as failed.
    const result = await runTaskInTerminal({ command: 'cargo test' });
    expect(result.dispatched).toBe(true);
    expect(result.run.tabId).toBe('term-1');
    expect(h.write).toHaveBeenCalledWith('pty-term-1', 'cargo test\r');
  });

  it('records the run against the tab it used', () => {
    return runTaskInTerminal({ command: 'npm test' }).then((result) => {
      expect(runForTab(result.run.tabId)?.command).toBe('npm test');
      expect(allRuns()).toHaveLength(1);
      clearRun(result.run.tabId);
      expect(allRuns()).toEqual([]);
    });
  });

  it('reuses an existing tab when the caller names one', async () => {
    h.ptys.set('existing', 'pty-existing');
    const result = await runTaskInTerminal({ command: 'ls', tabId: 'existing' });
    expect(result.dispatched).toBe(true);
    expect(h.createTerminalTab).not.toHaveBeenCalled();
    expect(h.write).toHaveBeenCalledWith('pty-existing', 'ls\r');
  });

  it('refuses an empty command instead of opening a shell and typing nothing', async () => {
    const result = await runTaskInTerminal({ command: '   ' });
    expect(result.dispatched).toBe(false);
    expect(result.reason).toMatch(/No command/);
    expect(h.createTerminalTab).not.toHaveBeenCalled();
    expect(allRuns()).toEqual([]);
  });

  it('reports a shell that never came up, rather than claiming success', async () => {
    h.createTerminalTab.mockImplementationOnce(async (cwd?: string, title?: string) => {
      h.setState({
        terminalTabs: [...h.state.terminalTabs, { id: 'term-slow', cwd: cwd ?? '', title: title ?? '' }],
        activeTerminalTabId: 'term-slow',
      });
    });
    const result = await runTaskInTerminal({ command: 'sleep 1' }, { timeoutMs: 20 });
    expect(result.dispatched).toBe(false);
    expect(result.reason).toMatch(/did not start/);
    // The run is still recorded: the tab exists, and the user can see it.
    expect(runForTab('term-slow')).not.toBeNull();
  });

  it('reports a write failure instead of claiming the task is running', async () => {
    h.ptys.set('t', 'pty-t');
    h.write.mockRejectedValueOnce(new Error('pty is gone'));
    const result = await runTaskInTerminal({ command: 'ls', tabId: 't' });
    expect(result.dispatched).toBe(false);
    expect(result.reason).toMatch(/pty is gone/);
  });

  it('trims the command and labels the tab with its first word', async () => {
    const result = await runTaskInTerminal({ command: '  pytest -q  ' });
    expect(h.write).toHaveBeenCalledWith(expect.any(String), 'pytest -q\r');
    expect(result.run.label).toBe('pytest');
  });
});

describe('the window-event seam', () => {
  it('runs a command from haru:terminal-run-request', async () => {
    const off = installRunHandoffListeners();
    requestTerminalRun({ command: 'echo hi', cwd: 'C:/dev/haru', origin: 'debug' });
    // The listener dispatches asynchronously; wait for the write.
    await vi.waitFor(() => expect(h.write).toHaveBeenCalled());
    expect(h.write.mock.calls[0][1]).toBe('echo hi\r');
    off();
  });

  it('ignores a request with no command', () => {
    const off = installRunHandoffListeners();
    window.dispatchEvent(new CustomEvent(RUN_REQUEST_EVENT, { detail: { command: '' } }));
    expect(h.write).not.toHaveBeenCalled();
    expect(h.addNotification).not.toHaveBeenCalled();
    off();
  });

  it('attaches a reported session to the matching pane', () => {
    const off = installRunHandoffListeners();
    h.setState({ terminalTabs: [{ id: 'term-1', cwd: 'C:/dev/haru', title: 'pwsh' }] });
    reportDebugSession(link({ program: 'C:/dev/haru/app.py' }));
    expect(debugLinkForTab('term-1')?.sessionId).toBe('s1');
    off();
  });

  it('drops a session the debug side reports as finished', () => {
    const off = installRunHandoffListeners();
    h.setState({ terminalTabs: [{ id: 'term-1', cwd: 'C:/dev/haru', title: 'pwsh' }] });
    reportDebugSession(link());
    reportDebugSession(link({ status: 'terminated' }));
    expect(allDebugLinks()).toEqual([]);
    off();
  });

  it('tears its listeners down, so a remount does not double-run', async () => {
    const off = installRunHandoffListeners();
    off();
    requestTerminalRun({ command: 'echo hi' });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(h.write).not.toHaveBeenCalled();
  });

  it('two installs leave exactly one live listener each after one teardown', async () => {
    const offA = installRunHandoffListeners();
    const offB = installRunHandoffListeners();
    offA();
    requestTerminalRun({ command: 'echo once' });
    await vi.waitFor(() => expect(h.write).toHaveBeenCalledTimes(1));
    offB();
  });

  it('notices a session that matches no pane, and does not invent one', () => {
    const off = installRunHandoffListeners();
    h.setState({ terminalTabs: [{ id: 'term-1', cwd: 'C:/elsewhere', title: 'pwsh' }] });
    reportDebugSession(link({ program: 'C:/dev/haru/app.py' }));
    expect(allDebugLinks()).toHaveLength(1);
    expect(allDebugLinks()[0].tabId).toBeNull();
    off();
  });
});
