import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('../../../lib/transport', () => ({
  invoke: invokeMock,
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import DashboardView from '../DashboardView';
import EvoPanelHost from '../../evo/EvoPanelHost';
import { resetEvoStoreForTests } from '../../evo/evoStore';
import { USAGE_HISTORY_KEY, localDateKey } from '../usageHistory';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import { useAgentWindowStore } from '../../agentStore';
import { useEvoStore } from '../../evo/evoStore';
import type { ConversationItem } from '../../conversations/useConversations';

const activeStrategy = {
  id: 'cand',
  name: 'careful-repair',
  description: 'Repair carefully.',
  verify_before_done: true,
  investigate_first: false,
  max_continuation_nudges: 3,
  source: 'evolved',
  scope: 'C:/work/alpha',
  status: 'active',
  version: 2,
  score: 0.75,
  trials: 4,
  wins: 3,
  created_at_ms: 1,
  updated_at_ms: 2,
};

const findings = [
  {
    id: 'f1',
    kind: 'loop',
    severity: 'warning',
    session_id: 's1',
    project_dir: 'C:/work/alpha',
    title: 'Agent loop repeated',
    detail: 'The same command ran five times in a row.',
    occurrences: 3,
    detected_at_ms: 1,
    updated_at_ms: 2,
    dismissed_at_ms: null,
  },
  {
    id: 'f2',
    kind: 'error',
    severity: 'critical',
    title: 'Unhandled panic',
    detail: 'Tool call panicked while parsing.',
    occurrences: 1,
    detected_at_ms: 1,
    updated_at_ms: 2,
    dismissed_at_ms: null,
  },
  {
    id: 'f3',
    kind: 'loop',
    severity: 'info',
    title: 'Dismissed finding',
    detail: 'Should not be listed.',
    occurrences: 1,
    detected_at_ms: 1,
    updated_at_ms: 2,
    dismissed_at_ms: 5,
  },
];

const room = {
  id: 'room-1',
  name: 'Release room',
  objective: 'Ship v1',
  kind: 'feature',
  status: 'running',
  workspace_dir: 'C:/work/alpha',
  progress: 50,
  created_at_ms: 1,
  updated_at_ms: 2,
  members_count: 2,
  active_agents: 1,
  tasks_total: 2,
  tasks_done: 1,
  blockers_count: 0,
};

function conversation(threadId: string, title: string, startedAtMs: number): ConversationItem {
  return {
    sessionId: `s-${threadId}`,
    threadId,
    sessionIds: [`s-${threadId}`],
    dir: 'C:/work/alpha',
    mode: 'agent',
    title,
    status: 'completed',
    startedAtMs,
    running: false,
  };
}

const today = new Date();
const todayKey = localDateKey(today);
const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
const dayBefore = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 2);

const conversations = [
  conversation('t1', 'Today task', today.getTime()),
  conversation('t2', 'Yesterday task', yesterday.getTime()),
];

function mockHappyPath() {
  invokeMock.mockImplementation(async (cmd: string) => {
    switch (cmd) {
      case 'room_list':
        return [room];
      case 'evo_status':
        return {
          scope: 'C:/work/alpha',
          active: activeStrategy,
          strategies: [activeStrategy],
          validated_episodes: 2,
          total_episodes: 3,
          last_report: null,
        };
      case 'evo_history':
        return [];
      case 'evo_intelligence':
        return null;
      case 'evo_strategies':
        return [activeStrategy];
      case 'evo_episodes':
        return [];
      case 'evo_skills':
        return [];
      case 'harness_dynamic_goal_get':
        return null;
      case 'bug_hunter_list':
        return findings;
      case 'bug_hunter_dismiss':
        return { ...findings[0], dismissed_at_ms: 10 };
      case 'bug_hunter_clear':
        return true;
      case 'bug_hunter_scan':
        return [findings[1]];
      case 'bug_hunter_setup':
        return {
          bot_id: 'bot-bug',
          bot_name: 'Bug Hunter',
          room_id: 'room-bug',
          room_title: 'Bug Hunter',
          created_bot: true,
          created_room: true,
        };
      case 'get_config':
        return { persona_models: '' };
      default:
        return null;
    }
  });
}

function statValue(label: string): string | null | undefined {
  const dt = screen.getByText(label);
  return dt.parentElement?.querySelector('dd')?.textContent;
}

beforeEach(() => {
  localStorage.removeItem(USAGE_HISTORY_KEY);
  localStorage.setItem(
    USAGE_HISTORY_KEY,
    JSON.stringify({
      [localDateKey(yesterday)]: 2,
      [localDateKey(dayBefore)]: 1,
    }),
  );
  invokeMock.mockReset();
  mockHappyPath();
  resetEvoStoreForTests();
  useHaruStore.setState({
    projects: [
      { id: 'p1', name: 'Alpha', path: 'C:/work/alpha', added_at: 1, last_opened_at: 1 },
    ],
    currentProject: {
      id: 'p1',
      name: 'Alpha',
      path: 'C:/work/alpha',
      added_at: 1,
      last_opened_at: 1,
    },
    selectedProject: null,
  });
  useStore.setState({ theme: 'nord', themeMode: 'dark' });
  useAgentWindowStore.setState({
    view: 'dashboard',
    openConversationId: null,
    openRoomId: null,
    settingsOpen: false,
  });
});

afterEach(() => {
  cleanup();
  localStorage.removeItem(USAGE_HISTORY_KEY);
});

describe('DashboardView', () => {
  it('renders the activity heatmap, details, EVO summary and Bug Hunter findings', async () => {
    const { container } = render(
      <>
        <DashboardView conversations={conversations} />
        <EvoPanelHost />
      </>,
    );

    // Heatmap: 53 weeks x 7 days, month + weekday labels, legend and tooltips.
    expect(container.querySelectorAll('[data-heat-cell="true"]')).toHaveLength(371);
    expect(screen.getByText('Mon')).toBeInTheDocument();
    expect(screen.getByText('Wed')).toBeInTheDocument();
    expect(screen.getByText('Fri')).toBeInTheDocument();
    expect(screen.getByText('Less')).toBeInTheDocument();
    expect(screen.getByText('More')).toBeInTheDocument();
    expect(container.querySelectorAll('.haw-dash-heat-month').length).toBe(53);
    const todayCell = container.querySelector(`[data-heat-cell="true"][data-date="${todayKey}"]`);
    expect(todayCell?.getAttribute('title')).toContain(todayKey);
    expect(todayCell?.getAttribute('title')).toContain('uses');

    // Today was recorded on mount and conversations seeded yesterday/day-before.
    expect(statValue('Active days')).toBe('3');
    expect(statValue('Current streak')).toBe('3');
    expect(statValue('Longest streak')).toBe('3');
    expect(statValue('Sessions')).toBe('2');
    expect(statValue('Projects')).toBe('1');
    await waitFor(() => expect(statValue('Rooms')).toBe('1'));
    const stored = JSON.parse(localStorage.getItem(USAGE_HISTORY_KEY) ?? '{}');
    expect(stored[todayKey]).toBeGreaterThanOrEqual(1);

    // Details section.
    expect(screen.getByText(/3 of 7 days active/)).toBeInTheDocument();
    expect(screen.getByText('0 running · 0 queued')).toBeInTheDocument();
    expect(screen.getByText('Release room')).toBeInTheDocument();
    expect(screen.getByText('1/2 tasks')).toBeInTheDocument();
    fireEvent.click(screen.getByText('App information'));
    expect(screen.getByText('Aleph 0.1.0')).toBeInTheDocument();
    expect(screen.getByText('C:/work/alpha')).toBeInTheDocument();
    expect(screen.getByText('nord (dark)')).toBeInTheDocument();
    expect(screen.getByText('Web preview')).toBeInTheDocument();
    expect(screen.queryByText('Counts')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /Today task/ }));
    expect(useAgentWindowStore.getState().openConversationId).toBe('t1');

    // EVO card.
    expect(await screen.findByText('careful-repair')).toBeInTheDocument();
    expect(screen.getByText('v2')).toBeInTheDocument();
    expect(screen.getByText('score 0.75')).toBeInTheDocument();
    expect(screen.getByText('2 validated / 3 episodes')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Open EVO/ }));
    expect(await screen.findByRole('dialog', { name: 'EVO strategy' })).toBeInTheDocument();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('evo_status', { dir: 'C:/work/alpha' }),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Back' }));

    // Bug Hunter active findings only (dismissed one hidden).
    expect(await screen.findByText('Agent loop repeated')).toBeInTheDocument();
    expect(screen.getByText('Warning')).toBeInTheDocument();
    expect(screen.getByText('3×')).toBeInTheDocument();
    expect(screen.getByText('The same command ran five times in a row.')).toBeInTheDocument();
    expect(screen.getByText('Unhandled panic')).toBeInTheDocument();
    expect(screen.queryByText('Dismissed finding')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Dismiss Agent loop repeated' }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('bug_hunter_dismiss', { id: 'f1' }),
    );
    await waitFor(() => expect(screen.queryByText('Agent loop repeated')).toBeNull());

    fireEvent.click(screen.getByRole('button', { name: /Clear/ }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('bug_hunter_clear'));
    expect(await screen.findByText('No loops or errors detected')).toBeInTheDocument();
  });

  it('shows the latest EVO change, unseen marker, pending proposals and opens the timeline', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'room_list':
          return [];
        case 'evo_status':
          return {
            scope: 'C:/work/alpha',
            active: activeStrategy,
            strategies: [activeStrategy],
            validated_episodes: 2,
            total_episodes: 3,
            last_report: null,
            pending_proposals: 1,
            min_validated_episodes: 2,
          };
        case 'evo_history':
          return [
            {
              id: 'h1',
              scope: 'C:/work/alpha',
              version: 4,
              verdict: 'promoted',
              strategy_id: 'cand',
              strategy_name: 'careful-repair',
              previous_strategy_id: 'std',
              previous_strategy_name: 'standard',
              reason: 'benchmark win',
              benchmark_verdict: 'promoted',
              benchmark_message: 'benchmark win',
              fitness_delta: 0.12,
              validated_episodes: 4,
              generation: 4,
              evidence_ids: ['e1', 'e2'],
              created_at_ms: Date.now() - 7_200_000,
              diff: {},
            },
          ];
        case 'evo_intelligence':
          return null;
        case 'bug_hunter_list':
          return [];
        default:
          return null;
      }
    });
    useEvoStore.getState().recordEvent(
      {
        scope: 'C:/work/alpha',
        kind: 'promoted',
        strategy_id: 'cand',
        strategy_name: 'careful-repair',
        generation: 4,
        timestamp_ms: Date.now(),
      },
      'live-change',
      true,
    );
    render(
      <>
        <DashboardView conversations={[]} />
        <EvoPanelHost />
      </>,
    );
    expect(await screen.findByText('Promoted careful-repair gen 4')).toBeInTheDocument();
    expect(screen.getByLabelText('Unseen EVO strategy change')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '1 pending' })).toBeInTheDocument();
    fireEvent.click(screen.getByTitle('Open EVO history'));
    expect(await screen.findByRole('dialog', { name: 'EVO strategy' })).toBeInTheDocument();
  });

  it('runs a Bug Hunter scan and shows the returned findings', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'room_list':
          return [];
        case 'evo_status':
          throw new Error('evo unavailable');
        case 'bug_hunter_list':
          return [];
        case 'bug_hunter_scan':
          return [findings[1]];
        default:
          return null;
      }
    });

    render(<DashboardView conversations={[]} />);
    expect(await screen.findByText('No loops or errors detected')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Scan/ }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('bug_hunter_scan', { dir: 'C:/work/alpha' }),
    );
    expect(await screen.findByText('Unhandled panic')).toBeInTheDocument();
    expect(screen.getByText('EVO status unavailable.')).toBeInTheDocument();
  });

  it('sets up Bug Hunter from the card and opens its room', async () => {
    render(<DashboardView conversations={[]} />);

    fireEvent.click(await screen.findByRole('button', { name: /Set up Bug Hunter/ }));

    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('bug_hunter_setup'));
    await waitFor(() => expect(useAgentWindowStore.getState().openRoomId).toBe('room-bug'));
    expect(useAgentWindowStore.getState().view).toBe('rooms');
  });

  it('degrades quietly when Bug Hunter setup is unavailable', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'bug_hunter_list') return [];
      if (cmd === 'room_list') return [];
      if (cmd === 'bug_hunter_setup') throw new Error('Command bug_hunter_setup not found');
      return null;
    });

    render(<DashboardView conversations={[]} />);
    fireEvent.click(await screen.findByRole('button', { name: /Set up Bug Hunter/ }));

    expect(
      await screen.findByText('Bug Hunter setup is unavailable in this build.'),
    ).toBeInTheDocument();
    expect(useAgentWindowStore.getState().openRoomId).toBeNull();
    expect(useAgentWindowStore.getState().view).toBe('dashboard');
  });

  it('shows the configured Bug Hunter model and opens Agent settings from it', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'get_config') {
        return {
          persona_models: JSON.stringify({
            bug: { provider: 'openai', model: 'gpt-5.6-sol' },
          }),
        };
      }
      if (cmd === 'bug_hunter_list') return [];
      if (cmd === 'room_list') return [];
      return null;
    });

    render(<DashboardView conversations={[]} />);

    expect(await screen.findByText('openai · gpt-5.6-sol')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Agent settings' }));
    expect(useAgentWindowStore.getState().settingsOpen).toBe(true);
  });

  it('degrades quietly when EVO, rooms and Bug Hunter commands are unavailable', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'bug_hunter_list') throw new Error('unavailable');
      if (cmd === 'room_list') throw new Error('unavailable');
      if (cmd === 'evo_status') throw new Error('unavailable');
      return null;
    });

    render(<DashboardView conversations={[]} />);

    expect(screen.queryByText('Dashboard')).toBeNull();
    expect(screen.getByText('Aleph 0.1.0')).toBeInTheDocument();
    expect(await screen.findByText('Bug Hunter is unavailable in this build.')).toBeInTheDocument();
    expect(await screen.findByText('EVO status unavailable.')).toBeInTheDocument();
    expect(containerHasHeatmap()).toBe(true);
  });
});

function containerHasHeatmap(): boolean {
  return document.querySelectorAll('[data-heat-cell="true"]').length === 371;
}
