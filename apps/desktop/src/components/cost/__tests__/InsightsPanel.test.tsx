// Insights - the host that makes the four new surfaces reachable.
//
// Before this host existed, CostPanel, ImpactPanel, BranchSwitcher and
// SessionRewind were all unreachable: correct components behind no entry point.
// The two things worth protecting are therefore (a) every segment actually
// renders its own panel, and (b) the "no project" case is an explanation rather
// than a blank pane. The panels' own behaviour is covered by their own tests.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  harnessProjectThread: vi.fn(),
  project: { currentProject: { path: 'C:/proj' } as { path: string } | null },
  openFile: vi.fn(),
}));

vi.mock('../../../lib/api/harness', () => ({ harnessProjectThread: h.harnessProjectThread }));

vi.mock('../../../store', () => ({
  useStore: (selector: (s: unknown) => unknown) => selector({ openFile: h.openFile }),
}));

vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) => selector(h.project),
}));

// The four surfaces are stubbed so the assertions stay about the HOST: which
// segment mounts which panel, and with which props.
vi.mock('../../impact/ImpactPanel', () => ({
  default: ({ dir, onOpenFile }: { dir: string; onOpenFile?: (p: string) => void }) => (
    <div data-testid="impact" data-dir={dir}>
      <button type="button" onClick={() => onOpenFile?.('src/a.ts')}>
        open from impact
      </button>
    </div>
  ),
}));

vi.mock('../CostPanel', () => ({
  default: ({ dir }: { dir: string }) => <div data-testid="cost" data-dir={dir} />,
}));

vi.mock('../../git/BranchSwitcher', () => ({
  default: ({ dir }: { dir?: string | null }) => <div data-testid="branches" data-dir={dir ?? ''} />,
}));

vi.mock('../../git/SessionRewind', () => ({
  default: ({ dir, sessionId }: { dir: string; sessionId: string }) => (
    <div data-testid="rewind" data-dir={dir} data-session={sessionId} />
  ),
}));

import InsightsPanel from '../InsightsPanel';

beforeEach(() => {
  h.project.currentProject = { path: 'C:/proj' };
  h.openFile.mockReset();
  h.harnessProjectThread.mockReset().mockResolvedValue([]);
});

describe('segment reach', () => {
  it('every segment is in the tab list, with exactly one selected', () => {
    render(<InsightsPanel />);
    const tabs = screen.getAllByRole('tab');
    expect(tabs.map((t) => t.textContent)).toEqual(['Blast', 'Cost', 'Branches', 'Rewind']);
    expect(tabs.filter((t) => t.getAttribute('aria-selected') === 'true')).toHaveLength(1);
  });

  it('blast radius is the default and receives the project directory', () => {
    render(<InsightsPanel />);
    const panel = screen.getByTestId('impact');
    expect(panel).toHaveAttribute('data-dir', 'C:/proj');
  });

  it('each segment mounts its own panel', async () => {
    const user = userEvent.setup();
    render(<InsightsPanel />);

    await user.click(screen.getByRole('tab', { name: /Cost/ }));
    expect(screen.getByTestId('cost')).toHaveAttribute('data-dir', 'C:/proj');
    expect(screen.queryByTestId('impact')).not.toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: /Branches/ }));
    expect(screen.getByTestId('branches')).toHaveAttribute('data-dir', 'C:/proj');

    await user.click(screen.getByRole('tab', { name: /Rewind/ }));
    expect(screen.queryByTestId('impact')).not.toBeInTheDocument();
  });

  it('honours an initial segment, so a command can deep-link into one', () => {
    render(<InsightsPanel initialTab="cost" />);
    expect(screen.getByTestId('cost')).toBeInTheDocument();
  });

  it('wires a blast-radius file jump through the store', async () => {
    const user = userEvent.setup();
    render(<InsightsPanel />);
    await user.click(screen.getByText('open from impact'));
    expect(h.openFile).toHaveBeenCalledWith('src/a.ts');
  });
});

describe('with no project open', () => {
  beforeEach(() => {
    h.project.currentProject = null;
  });

  it('explains why nothing is shown instead of rendering a broken panel', () => {
    render(<InsightsPanel />);
    expect(screen.getByText(/Open a project first/)).toBeInTheDocument();
    expect(screen.queryByTestId('impact')).not.toBeInTheDocument();
  });
});

describe('the rewind segment', () => {
  it('picks the newest session by default and lets another be chosen', async () => {
    const user = userEvent.setup();
    h.harnessProjectThread.mockResolvedValue([
      {
        task_seq: 1,
        session_id: 's-1',
        goal: 'First job',
        status: 'done',
        started_at_ms: 1,
        ended_at_ms: 2,
        turns_used: 1,
        files_changed: [{ path: 'a.ts', action: 'edit' }],
        messages: [],
      },
      {
        task_seq: 2,
        session_id: 's-2',
        goal: 'Second job',
        status: 'done',
        started_at_ms: 3,
        ended_at_ms: 4,
        turns_used: 1,
        files_changed: [],
        messages: [],
      },
    ]);
    render(<InsightsPanel initialTab="rewind" />);
    expect(await screen.findByTestId('rewind')).toHaveAttribute('data-session', 's-2');

    await user.click(screen.getByText('First job'));
    expect(screen.getByTestId('rewind')).toHaveAttribute('data-session', 's-1');
  });

  it('a failed session read is a real error, not a silent empty list', async () => {
    h.harnessProjectThread.mockRejectedValue(new Error('harness_project_thread join failed'));
    render(<InsightsPanel initialTab="rewind" />);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('harness_project_thread join failed');
    expect(screen.queryByTestId('rewind')).not.toBeInTheDocument();
  });

  it('a project with no sessions says so', async () => {
    render(<InsightsPanel initialTab="rewind" />);
    expect(await screen.findByText(/no agent sessions yet/)).toBeInTheDocument();
  });
});
