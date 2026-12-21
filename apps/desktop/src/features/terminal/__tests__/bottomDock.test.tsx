// BottomDock - the task manager has to be a dock tab, not dead code.
//
// A panel that is not in `DOCK_Tabs` is unreachable no matter how correct it is,
// which is exactly how the cost/impact/git/rewind surfaces were stranded before
// their host existed. So the assertion here is deliberately about reach.
//
// It also covers the palette's "Run a task" rows end to end. They used to be
// permanently empty: the dock seeded them through `hasFile: () => false`, which
// makes every marker look absent. The seeds now come from a real `fs_exists`
// probe, and they have to survive into the rendered rows or the whole feature is
// still dead with better manners.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

// The palette's only framer-motion usage is a 160ms opacity fade; the props are
// not DOM attributes, so they are stripped rather than rendered.
const ANIMATION_PROPS = new Set(['initial', 'animate', 'exit', 'transition']);

vi.mock('framer-motion', () => ({
  motion: {
    div: ({ children, ...rest }: { children?: unknown; [k: string]: unknown }) => {
      const dom: Record<string, unknown> = {};
      for (const [key, value] of Object.entries(rest)) {
        if (ANIMATION_PROPS.has(key)) continue;
        dom[key] = value;
      }
      return <div {...dom}>{children as never}</div>;
    },
  },
  AnimatePresence: ({ children }: { children?: unknown }) => <>{children as never}</>,
}));

vi.mock('../TerminalSplitView', () => ({
  TerminalSplitView: ({ isActive }: { isActive?: boolean }) => (
    <div data-testid="split-view" data-active={String(Boolean(isActive))} />
  ),
}));
vi.mock('../TaskManagerPanel', () => ({
  TaskManagerPanel: () => <div data-testid="task-manager" />,
}));
vi.mock('../../search/SearchPanel', () => ({ default: () => <div data-testid="search" /> }));
vi.mock('../../../components/DiagnosticsPanel', () => ({ default: () => <div data-testid="problems" /> }));
vi.mock('../../../components/OutputPanel', () => ({ default: () => <div data-testid="output" /> }));
vi.mock('../../../components/PortsPanel', () => ({ default: () => <div data-testid="ports" /> }));
vi.mock('../../../components/debug/DebugConsole', () => ({ default: () => <div data-testid="debug" /> }));
vi.mock('../../../lib/api/diagnostics', () => ({
  getDiagnosticSummary: vi.fn(() => Promise.resolve({ error_count: 0, warning_count: 0 })),
}));

const h = vi.hoisted(() => {
  const state = { bottomDockTab: 'terminal' as string };
  return {
    state,
    fsExists: vi.fn(async (path: string) => path.endsWith('/Cargo.toml')),
    setBottomDockTab: (tab: string) => {
      state.bottomDockTab = tab;
    },
  };
});

// The real one goes through the Tauri bridge, which is not there in jsdom.
vi.mock('../../../lib/api/files', () => ({ fsExists: h.fsExists }));

vi.mock('../../../store', () => ({
  useStore: (selector: (s: unknown) => unknown) =>
    selector({ ...h.state, setBottomDockTab: h.setBottomDockTab, terminalTabs: [] }),
}));

// The palette reads the active project (for its env profiles and its task
// list), so the dock's dependency on the project store has to be pinned too.
vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) =>
    selector({ currentProject: { path: 'C:/proj' } }),
}));

import { BottomDock } from '../BottomDock';
import { SurfaceSwitchProvider } from '../../../lib/surfaceContext';

beforeEach(() => {
  h.state.bottomDockTab = 'terminal';
  localStorage.clear();
  h.fsExists.mockClear();
  h.fsExists.mockImplementation(async (path: string) => path.endsWith('/Cargo.toml'));
});

describe('BottomDock', () => {
  it('lists every panel, with the task manager among them', () => {
    render(<BottomDock isActive />);
    const tabs = screen.getAllByRole('tab');
    expect(tabs.map((t) => t.getAttribute('title'))).toEqual([
      'Terminal',
      'Tasks',
      'Search',
      'Problems',
      'Output',
      'Ports',
    ]);
    expect(tabs.filter((t) => t.getAttribute('aria-selected') === 'true')).toHaveLength(1);
  });

  it('keeps the unfinished Debug Console out of the strip and off a stale selection', async () => {
    h.state.bottomDockTab = 'debug';
    render(<BottomDock isActive />);
    expect(screen.queryByTitle('Debug Console')).toBeNull();
    // The panel body is retained (mounted) but a persisted selection must not
    // land on a tab the user cannot see: Terminal is what renders.
    expect(screen.getByTitle('Terminal')).toHaveAttribute('aria-selected', 'true');
    await waitFor(() => expect(h.state.bottomDockTab).toBe('terminal'));
  });

  it('mounts the task manager on the Tasks tab', async () => {
    const user = userEvent.setup();
    render(<BottomDock isActive />);
    // The panels stay mounted so a tab switch does not reset a poll.
    expect(screen.getByTestId('task-manager')).toBeInTheDocument();

    await user.click(screen.getByTitle('Tasks'));
    expect(h.state.bottomDockTab).toBe('tasks');
  });

  it('offers the project’s real tools in the palette’s “Run a task” group', async () => {
    const user = userEvent.setup();
    render(<BottomDock isActive />);
    await user.click(screen.getByTitle('Find or run a terminal command'));

    // The seed is a filesystem probe, so the row lands a tick after the click.
    await waitFor(() =>
      expect(
        screen.getAllByRole('button').map((b) => b.getAttribute('data-palette-action')),
      ).toContain('run.profile:validator:cargo'),
    );
    expect(h.fsExists).toHaveBeenCalledWith('C:/proj/Cargo.toml');
    // And it was stored, because the run path looks the profile up by id again.
    expect(JSON.parse(localStorage.getItem('haru:terminal-env-profiles:c:/proj') ?? '[]')).toHaveLength(1);
  });

  it('offers no task rows for a project with none of the marker files', async () => {
    h.fsExists.mockImplementation(async () => false);
    const user = userEvent.setup();
    render(<BottomDock isActive />);
    await user.click(screen.getByTitle('Find or run a terminal command'));

    // Every probe settles in the microtask queue, so by the time `waitFor`'s
    // first tick runs the seed decision has already been made - the negative is
    // asserted against a finished tree, not a pending one.
    await waitFor(() => expect(h.fsExists).toHaveBeenCalledWith('C:/proj/Cargo.toml'));
    expect(
      screen
        .getAllByRole('button')
        .map((b) => b.getAttribute('data-palette-action'))
        .filter((id) => id?.startsWith('run.profile:')),
    ).toEqual([]);
  });

  it('suspends the terminal while the IDE surface is hidden', () => {
    const switchTo = async () => true;
    const { rerender } = render(
      <SurfaceSwitchProvider value={{ surface: 'ide', switchTo }}>
        <BottomDock isActive />
      </SurfaceSwitchProvider>,
    );
    expect(screen.getByTestId('split-view')).toHaveAttribute('data-active', 'true');

    rerender(
      <SurfaceSwitchProvider value={{ surface: 'agent', switchTo }}>
        <BottomDock isActive />
      </SurfaceSwitchProvider>,
    );
    // The dock and PTY stay mounted; only the UI claim on focus/geometry stops.
    expect(screen.getByTestId('split-view')).toHaveAttribute('data-active', 'false');
  });
});
