// The Run & Debug panel as a SURFACE: what it says when nothing is running, how
// each session phase looks, what a section contains, and - the part that is easy
// to fake - what it refuses to claim about breakpoints and stack frames.
//
// THE SKEPTICISM IS THE POINT. `debugStore.ts` has two known gaps that no amount
// of UI polish can fix from here:
//
//   - unticking a breakpoint never re-sends the set, so a "disabled" breakpoint
//     is still armed on the adapter;
//   - `dap_set_breakpoints` answers with a per-line `verified` flag and every
//     call site discards the reply, so verified and unverified are the same
//     pixels.
//
// A panel that draws a green tick, or that greys out a disabled breakpoint and
// calls it disarmed, would be worse than one that says nothing. These tests pin
// that it says something instead.
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup, fireEvent, within } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getEditors: () => [], getModels: () => [] } }));

import DebugPanel from '../DebugPanel';
import DebugConsole from '../DebugConsole';
import { useDebugStore, type DebugSessionState } from '../../../store/debugStore';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import type { DapFrame, DapScope, DapVariable } from '../../../lib/api/dap';

const PROJECT = '/w/demo';

const ADAPTERS = [
  {
    id: 'python',
    type: 'python',
    label: 'Python',
    installed: true,
    available: true,
    probeDetail: 'python 3.12',
    detail: 'python',
  },
];

function frame(id: number, name: string, line: number): DapFrame {
  return {
    id,
    name,
    source: { name: `${name}.py`, path: `/w/demo/${name}.py` },
    line,
    column: 0,
    endLine: line + 4,
    endColumn: 0,
  };
}

function variable(name: string, value: string): DapVariable {
  return { name, value, type: 'str', variablesReference: 0 };
}

function session(overrides: Partial<DebugSessionState> = {}): DebugSessionState {
  return {
    id: 'py-1',
    adapterType: 'python',
    program: '/w/demo/app.py',
    status: 'running',
    error: null,
    threads: [],
    frames: [],
    activeThreadId: null,
    frameId: null,
    scopes: [],
    launchConfig: null,
    restarting: false,
    ...overrides,
  };
}

function routeInvoke(): void {
  invokeMock.mockImplementation(async (cmd: string) => {
    switch (cmd) {
      case 'dap_get_adapters':
        return ADAPTERS;
      case 'fs_exists':
        return false;
      default:
        return null;
    }
  });
}

/**
 * One section, found through its own header title rather than by role: a
 * header can contain an action button ("Refresh scopes and variables"), and
 * nesting a button inside a role=button header makes every name query ambiguous.
 */
function section(label: string): HTMLElement {
  const title = screen.getByText(label, { selector: '.haru-debug-section-title' });
  const owner = title.closest('section');
  if (!owner) throw new Error(`no <section> owns the "${label}" header`);
  return owner as HTMLElement;
}

/** The collapse control of a section - the whole header row, not the chevron. */
function headerOf(label: string): HTMLElement {
  const head = section(label).querySelector('[role="button"]');
  if (!head) throw new Error(`the "${label}" section has no header`);
  return head as HTMLElement;
}

beforeEach(() => {
  cleanup();
  invokeMock.mockReset();
  routeInvoke();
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
  });
  useHaruStore.setState({ currentProject: { path: PROJECT } as never });
  useStore.setState({
    slidePanelTabs: [],
    slidePanelActiveTab: undefined,
    notifications: [],
    openFile: (async () => {}) as never,
  });
});

afterEach(() => {
  cleanup();
});

describe('run + debug - the session state strip', () => {
  it('is present before anything is launched, and says so', () => {
    render(<DebugPanel />);
    const strip = screen.getByTestId('debug-session-state');
    // Idle is a phase of its own. A strip that only appeared once a session
    // existed is what made Start look the same either way.
    expect(strip.dataset.state).toBe('idle');
    expect(strip.textContent).toContain('No session');
    expect(screen.getByTestId('launch-start')).toBeTruthy();
  });

  it('names the phase, the adapter and the program once a session is live', () => {
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    const strip = screen.getByTestId('debug-session-state');
    expect(strip.dataset.state).toBe('running');
    expect(strip.textContent).toContain('Running');
    expect(strip.textContent).toContain('python');
    expect(strip.textContent).toContain('app.py');
  });

  it('offers Pause while running and Continue while paused - never both', () => {
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    const strip = screen.getByTestId('debug-session-state');
    expect(within(strip).getByRole('button', { name: /Pause/ })).toBeTruthy();
    expect(within(strip).queryByRole('button', { name: /Continue/ })).toBeNull();

    cleanup();
    useDebugStore.setState({ session: session({ status: 'paused', frameId: 1 }) });
    render(<DebugPanel />);
    const paused = screen.getByTestId('debug-session-state');
    expect(within(paused).getByRole('button', { name: /Continue/ })).toBeTruthy();
    expect(within(paused).queryByRole('button', { name: /Pause/ })).toBeNull();
  });

  it('shows the step controls only on a paused frame', () => {
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    expect(screen.queryByRole('button', { name: /Step over/ })).toBeNull();

    cleanup();
    useDebugStore.setState({ session: session({ status: 'paused', frameId: 1 }) });
    render(<DebugPanel />);
    expect(screen.getByRole('button', { name: /Step over/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: /Step in/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: /Step out/ })).toBeTruthy();
  });

  it('locks the launch form while a session is live, and explains the lock', () => {
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    const form = screen.getByTestId('launch-form');
    expect(form.className).toContain('haru-debug-launch-locked');
    expect(form.textContent).toContain('Locked while the session is live');
    // The form's own button has become Stop.
    expect(screen.queryByTestId('launch-start')).toBeNull();
    expect(screen.getByRole('button', { name: /Stop/ })).toBeTruthy();
    expect((screen.getByPlaceholderText('Program path') as HTMLInputElement).disabled).toBe(true);
  });
});

describe('run + debug - the launch form is grouped and labelled', () => {
  it('labels every group, so the fields are not identified by their placeholders', () => {
    render(<DebugPanel />);
    const form = screen.getByTestId('launch-form');
    for (const label of ['Configuration', 'What to launch', 'Where', 'Environment', 'Options']) {
      expect(form.textContent).toContain(label);
    }
    // Each control has a real <label for>, which is what makes the caption a
    // label rather than grey text near a box.
    for (const id of [
      'haru-launch-program',
      'haru-launch-args',
      'haru-launch-cwd',
      'haru-launch-runtime',
      'haru-launch-env-file',
      'haru-launch-env',
    ]) {
      const control = document.getElementById(id);
      expect(control, `missing control ${id}`).toBeTruthy();
      expect(
        form.querySelector(`label[for="${id}"]`),
        `control ${id} has no label`,
      ).toBeTruthy();
    }
  });

  it('still carries every launch field the previous pass added', () => {
    render(<DebugPanel />);
    expect(screen.getByPlaceholderText('Program path')).toBeTruthy();
    expect(
      screen.getByTitle('One argument per space. Wrap an argument that contains a space in quotes.'),
    ).toBeTruthy();
    expect(screen.getByPlaceholderText('runtimeExecutable')).toBeTruthy();
    expect(screen.getByPlaceholderText('.env')).toBeTruthy();
    expect(screen.getByPlaceholderText(/KEY=value/)).toBeTruthy();
    expect(screen.getByText('stop on entry')).toBeTruthy();
    expect(screen.getByText('just my code')).toBeTruthy();
  });

  it('collapses to a summary line, so the sections below stay reachable', () => {
    render(<DebugPanel />);
    const form = screen.getByTestId('launch-form');
    const header = form.querySelector('[role="button"]') as HTMLElement;
    expect(header.getAttribute('aria-expanded')).toBe('true');
    fireEvent.click(header);
    expect(header.getAttribute('aria-expanded')).toBe('false');
    // The summary survives the collapse, so what would be launched is still readable.
    expect(header.textContent).toContain('Launch');
    expect(screen.queryByPlaceholderText('Program path')).toBeNull();
    fireEvent.click(header);
    expect(screen.getByPlaceholderText('Program path')).toBeTruthy();
  });

  it('reopens itself when an empty state asks for the launch settings', () => {
    render(<DebugPanel />);
    const header = screen
      .getByTestId('launch-form')
      .querySelector('[role="button"]') as HTMLElement;
    fireEvent.click(header);
    fireEvent.click(
      within(section('Call stack')).getByRole('button', { name: 'Show launch settings' }),
    );
    expect(header.getAttribute('aria-expanded')).toBe('true');
    expect(document.activeElement).toBe(screen.getByTestId('launch-config-picker'));
  });
});

describe('run + debug - sections', () => {
  it('gives every section a label and an always-present count', () => {
    render(<DebugPanel />);
    for (const label of ['Call stack', 'Variables', 'Watch', 'Breakpoints']) {
      const header = headerOf(label);
      expect(header.getAttribute('aria-expanded')).toBe('true');
      // `(0)` is shown even when empty: an absent count is indistinguishable
      // from a forgotten one.
      expect(header.textContent).toMatch(/\(\d+\)/);
    }
  });

  it('collapses and expands from the whole header row', () => {
    render(<DebugPanel />);
    const header = headerOf('Breakpoints');
    fireEvent.click(header);
    expect(header.getAttribute('aria-expanded')).toBe('false');
    expect(within(section('Breakpoints')).queryByText(/No breakpoints yet/)).toBeNull();
    fireEvent.click(header);
    expect(header.getAttribute('aria-expanded')).toBe('true');
    expect(within(section('Breakpoints')).getByText('No breakpoints yet.')).toBeTruthy();
  });

  it('collapses from the keyboard too', () => {
    render(<DebugPanel />);
    const header = headerOf('Watch');
    fireEvent.keyDown(header, { key: 'Enter' });
    expect(header.getAttribute('aria-expanded')).toBe('false');
    fireEvent.keyDown(header, { key: ' ' });
    expect(header.getAttribute('aria-expanded')).toBe('true');
  });

  it('counts what the section actually holds', () => {
    const scopes: DapScope[] = [
      { name: 'Locals', variablesReference: 10, expensive: false },
      { name: 'Globals', variablesReference: 11, expensive: false },
    ];
    useDebugStore.setState({
      session: session({
        status: 'paused',
        frameId: 1,
        frames: [frame(1, 'main', 3)],
        scopes,
      }),
      variablesCache: {
        10: [variable('a', '1'), variable('b', '2')],
        11: [variable('c', '3')],
      },
      breakpoints: { '/w/demo/app.py': [{ line: 9, enabled: true }, { line: 20, enabled: true }] },
    });
    render(<DebugPanel />);

    expect(headerOf('Call stack').textContent).toContain('(1)');
    // Three variables across two scopes - the count answers "how much can I
    // look at", not "how many groups are there".
    expect(headerOf('Variables').textContent).toContain('(3)');
    expect(headerOf('Breakpoints').textContent).toContain('(2)');
  });
});

describe('run + debug - empty states', () => {
  it('gives the call stack and the variables an action, not just a sentence', () => {
    render(<DebugPanel />);
    const stack = section('Call stack');
    expect(within(stack).getByText('No debug session yet.')).toBeTruthy();
    expect(within(stack).getByRole('button', { name: 'Show launch settings' })).toBeTruthy();

    const vars = section('Variables');
    expect(within(vars).getByText('No debug session yet.')).toBeTruthy();
    expect(within(vars).getByRole('button', { name: 'Show launch settings' })).toBeTruthy();
  });

  it("'Show launch settings' focuses the configuration picker", () => {
    render(<DebugPanel />);
    fireEvent.click(within(section('Call stack')).getByRole('button', { name: 'Show launch settings' }));
    expect(document.activeElement).toBe(screen.getByTestId('launch-config-picker'));
  });

  it('tells a running session that there is nothing to see yet, and offers Pause', () => {
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    const stack = section('Call stack');
    expect(within(stack).getByText(/no stack to show/i)).toBeTruthy();
    expect(within(stack).getByRole('button', { name: 'Pause' })).toBeTruthy();
    expect(within(section('Variables')).getByRole('button', { name: 'Pause' })).toBeTruthy();
  });

  it('distinguishes "no session" from "running" from "paused" in the variables section', () => {
    render(<DebugPanel />);
    expect(section('Variables').textContent).toContain('No debug session yet.');

    cleanup();
    useDebugStore.setState({ session: session({ status: 'running' }) });
    render(<DebugPanel />);
    expect(section('Variables').textContent).toContain('Running - nothing to inspect.');

    cleanup();
    useDebugStore.setState({ session: session({ status: 'paused', frameId: 1 }) });
    render(<DebugPanel />);
    expect(section('Variables').textContent).toContain('No scopes for this frame.');
  });

  it('offers a real action for an empty breakpoint list', () => {
    render(<DebugPanel />);
    expect(
      within(section('Breakpoints')).getByRole('button', { name: /Toggle on the active line/ }),
    ).toBeTruthy();
  });

  it('tells an empty watch list how to add one', () => {
    render(<DebugPanel />);
    const watch = section('Watch');
    expect(within(watch).getByText('No expressions yet.')).toBeTruthy();
    expect(within(watch).getByRole('button', { name: 'Add an expression' })).toBeTruthy();
  });
});

describe('run + debug - breakpoints, stated honestly', () => {
  it('says that the verified flag is not read', () => {
    useDebugStore.setState({
      breakpoints: { '/w/demo/app.py': [{ line: 9, enabled: true }] },
    });
    render(<DebugPanel />);
    const list = section('Breakpoints');
    expect(list.textContent).toContain("does not read the adapter's verified flag");
    // And it does not draw a tick that would mean nothing.
    expect(list.querySelector('[data-verified]')).toBeNull();
  });

  it('says that a row marked off is still armed, and puts it in the checkbox tooltip', () => {
    useDebugStore.setState({
      breakpoints: {
        '/w/demo/app.py': [
          { line: 9, enabled: true },
          { line: 20, enabled: false },
        ],
      },
    });
    render(<DebugPanel />);
    const list = section('Breakpoints');
    expect(list.textContent).toContain('still armed on the adapter');
    const boxes = within(list).getAllByRole('checkbox');
    expect((boxes[0] as HTMLInputElement).title).toContain('the adapter keeps it armed');
    expect((boxes[1] as HTMLInputElement).title).toBe('Enable');
    // The armed/total count is per file, so "1/2" is on screen.
    expect(list.textContent).toContain('1/2');
  });

  it('does not claim a limitation that does not apply', () => {
    useDebugStore.setState({
      breakpoints: { '/w/demo/app.py': [{ line: 9, enabled: true }] },
    });
    render(<DebugPanel />);
    expect(section('Breakpoints').textContent).not.toContain('still armed on the adapter');
  });
});

describe('run + debug - the selected stack frame', () => {
  const frames = [frame(1, 'main', 3), frame(2, 'helper', 40)];

  it('marks the frame the variables came from', () => {
    useDebugStore.setState({ session: session({ status: 'paused', frames, frameId: 1 }) });
    render(<DebugPanel />);
    const stack = section('Call stack');
    const row = within(stack).getByText('main').closest('div');
    expect(row?.className).toContain('haru-debug-row-active');
    expect(within(stack).getByTitle(/read for this frame/).textContent).toBe('variables');
  });

  it('says the editor and the variables disagree instead of pretending otherwise', () => {
    useDebugStore.setState({ session: session({ status: 'paused', frames, frameId: 1 }) });
    render(<DebugPanel />);
    fireEvent.click(within(section('Call stack')).getByText('helper'));
    // The store never re-points `frameId`, so the badge has to stay on `main` and
    // the panel has to admit the mismatch rather than move a highlight that would
    // then be a lie about what the variables describe.
    const stack = section('Call stack');
    expect(stack.textContent).toContain('The editor moved to helper');
    expect(stack.textContent).toContain('does not switch them yet');
    expect(within(stack).getByText('main').closest('div')?.className).toContain(
      'haru-debug-row-active',
    );
    expect(within(stack).getByText('helper').closest('div')?.className).toContain(
      'haru-debug-row-focus',
    );
  });
});

describe('run + debug - the console speaks the same language', () => {
  it('shows the same strip, with the same phases, as the panel', () => {
    render(<DebugConsole />);
    const idle = screen.getByTestId('debug-console-state');
    expect(idle.dataset.state).toBe('idle');
    expect(idle.textContent).toContain('No session');

    cleanup();
    useDebugStore.setState({ session: session({ status: 'paused', frameId: 1 }) });
    render(<DebugConsole />);
    const paused = screen.getByTestId('debug-console-state');
    expect(paused.dataset.state).toBe('paused');
    expect(paused.textContent).toContain('Paused');
  });

  it('keeps the REPL closed until something is running', () => {
    render(<DebugConsole />);
    const repl = screen.getByLabelText('Evaluate an expression in the debuggee') as HTMLInputElement;
    expect(repl.disabled).toBe(true);
    expect(screen.getByRole('button', { name: 'Open Run & Debug' })).toBeTruthy();
  });

  it('counts the scrollback in the strip rather than in a floating label', () => {
    useDebugStore.setState({
      session: session({ status: 'running' }),
      console: [
        { kind: 'out', text: 'hello', time: 1 },
        { kind: 'err', text: 'boom', time: 2 },
      ],
    });
    render(<DebugConsole />);
    expect(screen.getByTestId('debug-console-state').textContent).toContain('2 lines');
  });
});