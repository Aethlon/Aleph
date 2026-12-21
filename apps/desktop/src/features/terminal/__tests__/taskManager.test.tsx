// Task manager - the projection the panel renders, and the commands it fires.
//
// The projection is where the "running first, failures never buried" ordering
// and the "a finished task cannot be stopped" rule live, so both are asserted
// here rather than through the DOM.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  listTasks: vi.fn(),
  invoke: vi.fn(),
  state: {
    terminalTabs: [] as { id: string; title: string }[],
    setActiveTerminalTab: vi.fn(),
    setTerminalVisible: vi.fn(),
    setRightPanelOpen: vi.fn(),
  },
}));

vi.mock('../taskManager', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../taskManager')>()),
  listTasks: h.listTasks,
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: h.invoke }));

vi.mock('../../../store', () => ({
  useStore: Object.assign(
    (selector: (s: unknown) => unknown) => selector(h.state),
    { getState: () => h.state },
  ),
}));

vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) => selector({ currentProject: { path: 'C:/proj' } }),
}));

import {
  formatElapsed,
  projectTasks,
  shortCwd,
  summariseTasks,
  type RawTask,
} from '../taskManager';
import { TaskManagerPanel } from '../TaskManagerPanel';
import {
  _resetPtyOwners,
  registerTerminalPty,
  terminalTabForPty,
} from '../sessionPersistence';

const row = (over: Partial<RawTask> = {}): RawTask => ({
  id: 'pty-1',
  kind: 'terminal',
  title: 'powershell.exe',
  command: 'powershell.exe',
  cwd: 'C:/dev/haru/frontend',
  status: 'running',
  pid: 4242,
  handle: null,
  started_at: 0,
  elapsed_ms: 65_000,
  killable: true,
  detail: null,
  ...over,
});

beforeEach(() => {
  _resetPtyOwners();
  h.state.terminalTabs = [];
  h.listTasks.mockReset().mockResolvedValue([]);
  h.invoke.mockReset().mockResolvedValue(undefined);
});

describe('projectTasks', () => {
  it('returns nothing for a non-array instead of throwing', () => {
    expect(projectTasks(null)).toEqual([]);
    expect(projectTasks('nope')).toEqual([]);
    expect(projectTasks([{ noId: true }])).toEqual([]);
  });

  it('keeps running work at the top, then failures, then the rest', () => {
    const tasks = projectTasks([
      row({ id: 'done', kind: 'job', status: 'completed', killable: false }),
      row({ id: 'failed', kind: 'job', status: 'failed', killable: false }),
      row({ id: 'live', status: 'running' }),
    ]);
    expect(tasks.map((t) => t.key)).toEqual([
      'terminal:live',
      'job:failed',
      'job:done',
    ]);
  });

  it('only offers Stop on a running, killable task', () => {
    const [running, exited, unkillable] = projectTasks([
      row({ id: 'a' }),
      row({ id: 'b', status: 'exited', killable: false }),
      row({ id: 'c', killable: false }),
    ]);
    expect(running.killable).toBe(true);
    // A dead PTY is already gone; a non-killable one has no handle to stop.
    expect(exited.killable).toBe(false);
    expect(unkillable.killable).toBe(false);
  });

  it('maps status onto a tone, and unknown statuses onto running', () => {
    const tones = projectTasks([
      row({ id: 'a' }),
      row({ id: 'b', status: 'completed' }),
      row({ id: 'c', status: 'error' }),
      row({ id: 'd', status: 'something-new' }),
    ]).map((t) => `${t.statusLabel}/${t.tone}`);
    // Running first (ties break on the key, never on a formatted clock), then
    // the failure, then the completed work.
    expect(tones).toEqual([
      'running/running',
      'running/running',
      'failed/error',
      'done/ok',
    ]);
  });

  it('a rename alias wins over the backend title, and the command is shown', () => {
    const [task] = projectTasks([row({ id: 'pty-1', title: 'powershell.exe' })], {
      aliases: new Map([['pty-1', 'build watcher']]),
    });
    expect(task.label).toBe('build watcher');
    expect(task.command).toBe('powershell.exe');
  });

  it('offers focus for a terminal whose PTY maps to a tab, and nothing otherwise', () => {
    const mapped = projectTasks([row({ id: 'pty-1' })], {
      terminalsByPty: new Map([['pty-1', { tabId: 'tab-9', title: 'build' }]]),
    });
    expect(mapped[0].focus).toEqual({ type: 'terminal', tabId: 'tab-9' });

    const orphan = projectTasks([row({ id: 'pty-2' })]);
    expect(orphan[0].focus).toEqual({ type: 'none' });

    // A chat background command always has somewhere to send you.
    const command = projectTasks([row({ id: '7', kind: 'command', handle: 7 })]);
    expect(command[0].focus).toEqual({ type: 'chat' });
  });

  it('a job is never focusable - there is no surface to focus it in', () => {
    const [job] = projectTasks([row({ id: 'j1', kind: 'job', handle: null })]);
    expect(job.focus).toEqual({ type: 'none' });
  });

  it('falls back to a shell basename for an unlabelled terminal', () => {
    const [task] = projectTasks([row({ id: 'pty-1', title: '', command: 'C:/Program Files/PowerShell/7/pwsh.exe' })]);
    expect(task.label).toBe('pwsh.exe');
  });
});

describe('formatElapsed', () => {
  it('reads the way a person would', () => {
    expect(formatElapsed(1_000)).toBe('just now');
    expect(formatElapsed(48_000)).toBe('48s');
    expect(formatElapsed(65_000)).toBe('1m 5s');
    expect(formatElapsed(120_000)).toBe('2m');
    expect(formatElapsed(3_725_000)).toBe('1h 2m');
    expect(formatElapsed(7_200_000)).toBe('2h');
  });

  it('never renders a nonsense duration', () => {
    expect(formatElapsed(-5)).toBe('0s');
    expect(formatElapsed(Number.NaN)).toBe('0s');
  });
});

describe('shortCwd', () => {
  it('keeps the last two segments and elides the rest', () => {
    expect(shortCwd('C:\\dev\\haru\\frontend')).toBe('…/haru/frontend');
    expect(shortCwd('C:/proj')).toBe('C:/proj');
    expect(shortCwd('')).toBe('');
  });
});

describe('summariseTasks', () => {
  it('counts what the user acts on', () => {
    const tasks = projectTasks([
      row({ id: 'a' }),
      row({ id: 'b', status: 'failed' }),
      row({ id: 'c', status: 'completed' }),
    ]);
    expect(summariseTasks(tasks)).toEqual({ total: 3, running: 1, failed: 1 });
  });
});

describe('the PTY -> tab registry', () => {
  it('records, reads back and forgets', () => {
    expect(terminalTabForPty('pty-1')).toBeNull();
    registerTerminalPty('tab-1', 'pty-1');
    expect(terminalTabForPty('pty-1')).toBe('tab-1');
    _resetPtyOwners();
    expect(terminalTabForPty('pty-1')).toBeNull();
  });

  it('ignores empty ids rather than poisoning the map', () => {
    registerTerminalPty('', '');
    expect(terminalTabForPty('')).toBeNull();
  });
});

describe('TaskManagerPanel', () => {
  it('says so plainly when there is nothing running', async () => {
    render(<TaskManagerPanel />);
    expect(await screen.findByText(/Nothing is running/)).toBeInTheDocument();
  });

  it('lists terminals, jobs and commands with the same columns', async () => {
    h.listTasks.mockResolvedValue([
      row({ id: 'pty-1' }),
      row({ id: 'j1', kind: 'job', title: 'npm run build', command: 'npm run build', cwd: 'C:/proj' }),
      row({ id: '7', kind: 'command', title: 'cargo test', command: 'cargo test', cwd: 'C:/proj', handle: 7 }),
    ]);
    render(<TaskManagerPanel />);
    expect(await screen.findByText('powershell.exe')).toBeInTheDocument();
    expect(screen.getByText('npm run build')).toBeInTheDocument();
    expect(screen.getByText('cargo test')).toBeInTheDocument();
    // Elapsed and status come from the projection, not from a second poll.
    expect(screen.getAllByText(/1m 5s/).length).toBeGreaterThan(0);
  });

  it('stops a terminal through terminal_kill with the PTY id', async () => {
    const user = userEvent.setup();
    h.listTasks.mockResolvedValue([row({ id: 'pty-1' })]);
    render(<TaskManagerPanel />);
    await user.click(await screen.findByTitle('Stop powershell.exe'));
    await waitFor(() => {
      expect(h.invoke).toHaveBeenCalledWith('terminal_kill', { id: 'pty-1' });
    });
  });

  it('stops a background job through background_cancel', async () => {
    const user = userEvent.setup();
    h.listTasks.mockResolvedValue([
      row({ id: 'j1', kind: 'job', title: 'npm run build', command: 'npm run build' }),
    ]);
    render(<TaskManagerPanel />);
    await user.click(await screen.findByTitle('Stop npm run build'));
    await waitFor(() => {
      expect(h.invoke).toHaveBeenCalledWith('background_cancel', { id: 'j1' });
    });
  });

  it('stops a chat command through kill_background_command with its msg id', async () => {
    const user = userEvent.setup();
    h.listTasks.mockResolvedValue([
      row({ id: '7', kind: 'command', title: 'cargo test', command: 'cargo test', handle: 7 }),
    ]);
    render(<TaskManagerPanel />);
    await user.click(await screen.findByTitle('Stop cargo test'));
    await waitFor(() => {
      expect(h.invoke).toHaveBeenCalledWith('kill_background_command', { msgId: 7, dir: 'C:/proj' });
    });
  });

  it('a failed Stop is shown on the row instead of pretending it worked', async () => {
    const user = userEvent.setup();
    h.listTasks.mockResolvedValue([row({ id: 'pty-1' })]);
    h.invoke.mockRejectedValue(new Error('No live background process for handle 7'));
    render(<TaskManagerPanel />);
    await user.click(await screen.findByTitle('Stop powershell.exe'));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('No live background process for handle 7');
  });

  it('a failed list read is a real error state, not an empty list', async () => {
    h.listTasks.mockRejectedValue(new Error('haru_task_list join failed: task panicked'));
    render(<TaskManagerPanel />);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('haru_task_list join failed: task panicked');
    expect(screen.queryByText(/Nothing is running/)).not.toBeInTheDocument();
  });

  it('focus on a terminal opens the dock on that tab', async () => {
    const user = userEvent.setup();
    registerTerminalPty('tab-9', 'pty-1');
    h.state.terminalTabs = [{ id: 'tab-9', title: 'build' }];
    h.listTasks.mockResolvedValue([row({ id: 'pty-1', title: 'powershell.exe' })]);
    render(<TaskManagerPanel />);
    await user.click(await screen.findByTitle('Bring this task into view'));
    expect(h.state.setActiveTerminalTab).toHaveBeenCalledWith('tab-9');
    expect(h.state.setTerminalVisible).toHaveBeenCalledWith(true);
  });

  it('never offers Stop for a task that already finished', async () => {
    h.listTasks.mockResolvedValue([row({ id: 'pty-1', status: 'exited', killable: false })]);
    render(<TaskManagerPanel />);
    await screen.findByText('powershell.exe');
    expect(screen.queryByTitle('Stop powershell.exe')).not.toBeInTheDocument();
  });
});
