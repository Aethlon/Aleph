import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('../../../lib/transport', () => ({
  invoke: invokeMock,
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import EvoPanel from '../EvoPanel';

const standardGenome = {
  planning: { strategy: 'inspect-then-edit' },
  context: { strategy: 'focused-files', max_tokens: 24000 },
  execution: { parallel_tools: true, code_mode: 'auto' },
  recovery: { max_retries: 1, strategy: 'repair-in-place' },
  verification: { strategy: 'focused', full_suite_fallback: true },
  skills: ['verify-before-finish'],
  model_routing: { default_model: null, fast_model: null, deep_model: null },
};

const standard = {
  id: 'std',
  name: 'standard',
  description: 'Balanced default strategy.',
  verify_before_done: true,
  investigate_first: false,
  max_continuation_nudges: 3,
  generation: 1,
  bot_id: null,
  genome: standardGenome,
  source: 'builtin',
  scope: 'C:/work/demo',
  status: 'active',
  version: 1,
  score: 0.5,
  trials: 2,
  wins: 1,
  created_at_ms: 1,
  updated_at_ms: 2,
};

const candidate = {
  ...standard,
  id: 'cand',
  name: 'careful-repair',
  description: 'Repair carefully.',
  generation: 2,
  genome: {
    ...standardGenome,
    planning: { strategy: 'investigate-plan-small-steps' },
    verification: { strategy: 'affected_tests', full_suite_fallback: true },
    model_routing: { default_model: null, fast_model: 'fast', deep_model: 'deep' },
  },
  status: 'retired',
  version: 2,
  score: 0.75,
  trials: 4,
  wins: 3,
};

const status = {
  scope: 'C:/work/demo',
  active: standard,
  strategies: [standard, candidate],
  validated_episodes: 2,
  total_episodes: 3,
  last_report: "no promotion: active strategy 'standard' kept",
  effective_guidance: 'EVO strategy: standard — Balanced default strategy.\nVerify before finishing.',
  min_validated_episodes: 2,
  pending_proposals: 0,
  benchmark: {
    verdict: 'promoted',
    message: 'benchmark win: fitness 0.9100 vs baseline 0.8200 (+0.0900)',
    baseline_fitness: 0.82,
    candidate_fitness: 0.91,
    fitness_delta: 0.09,
    correctness_pass: true,
    regression_pass: true,
    scenarios: 8,
  },
};

const historyEntry = {
  id: 'h1',
  scope: 'C:/work/demo',
  version: 1,
  verdict: 'rejected',
  strategy_id: 'cand',
  strategy_name: 'careful-repair',
  previous_strategy_id: 'std',
  previous_strategy_name: 'standard',
  reason: 'insufficient validated episodes (1/2)',
  benchmark_verdict: null,
  benchmark_message: null,
  fitness_delta: 0.03,
  validated_episodes: 1,
  generation: 2,
  evidence_ids: ['ep1'],
  created_at_ms: 1_700_000_000_000,
  diff: {},
};

const episode = {
  id: 'ep1',
  thread_id: 'thread-1',
  session_id: 'sess-1',
  strategy_id: 'std',
  goal: 'Fix the parser',
  context: 'implement feature',
  success: true,
  verified: true,
  validated: true,
  files_changed: 2,
  tool_calls: 4,
  had_error: false,
  duration_ms: 1200,
  evidence: 'cargo test passed',
  created_at_ms: 1_700_000_000_000,
};

const skill = {
  id: 'sk1',
  scope: 'C:/work/demo',
  bot_id: null,
  name: 'verify-before-finish',
  description: 'Verify changes with concrete evidence before declaring done.',
  content: 'Run the relevant build, tests, or checks for each change.',
  source_episode_ids: ['ep1', 'ep2'],
  confidence: 0.75,
  validated: true,
  generation: 2,
  created_at_ms: 1,
  updated_at_ms: 2,
  shared: false,
};

const goal = {
  thread_id: 'thread-1',
  objective: 'Ship the EVO panel',
  definition_of_done: ['panel renders'],
  constraints: [],
  focus: 'Wire the live event',
  progress: ['panel rendered', 'event listener mounted'],
  superseded: false,
  source: 'goal',
  revision: 4,
  updated_at_ms: 1_700_000_000_000,
};

function mockHappyPath() {
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'evo_status':
        return status;
      case 'evo_strategies':
        return [standard, candidate];
      case 'evo_history':
        return [historyEntry];
      case 'evo_episodes':
        return [episode];
      case 'evo_skills':
        return [skill];
      case 'evo_share_skill':
        return { ...skill, shared: true, updated_at_ms: 3 };
      case 'harness_dynamic_goal_get':
        return goal;
      case 'evo_record_outcome':
        return { ...episode, outcome: 'user_corrected' };
      case 'evo_evolve':
        return {
          scope: 'C:/work/demo',
          baseline: standard,
          promoted: null,
          rejected: ['careful-repair: insufficient validated episodes'],
          episodes_considered: 3,
          mutations: [],
          auto_rolled_back: false,
          message: "no promotion: active strategy 'standard' kept",
          benchmark: status.benchmark,
        };
      case 'evo_rollback':
        return standard;
      default:
        throw new Error(`unexpected command ${cmd}: ${JSON.stringify(args ?? {})}`);
    }
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  mockHappyPath();
});

afterEach(() => {
  cleanup();
});

describe('EvoPanel', () => {
  it('renders as a full-screen surface with a Back button that closes it', async () => {
    const onClose = vi.fn();
    render(<EvoPanel open onClose={onClose} dir="C:/work/demo" />);
    expect(await screen.findByRole('dialog', { name: 'EVO strategy' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Back' })).toBeInTheDocument();
    expect(await screen.findByText('How EVO is doing')).toBeInTheDocument();
    expect(screen.getByLabelText('What changes next run')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('shows independent outcomes and pauses only the selected project', async () => {
    const fallback = invokeMock.getMockImplementation()!;
    let paused = false;
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'evo_supervisor_control') {
        paused = args?.action === 'pause';
        return 1;
      }
      if (cmd !== 'evo_intelligence') return fallback(cmd, args);
      return {
        scope: args?.dir, paused, diagnostics: [], experiments: [], proposals: [], pending_jobs: 1,
        population: { size: 2, frontier: [], success_spread: 0 },
        judged_sessions: [
          { session: 'session-a', outcome: 'verified_success', tools: 3, duration_ms: 2000 },
          { session: 'session-b', outcome: 'false_completion', tools: 1, duration_ms: 1000 },
        ],
      };
    });
    render(<EvoPanel open onClose={vi.fn()} dir="C:/work/demo" />);
    fireEvent.click(await screen.findByRole('button', { name: 'Pause supervisor' }));
    expect(await screen.findByRole('button', { name: 'Resume supervisor' })).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('evo_supervisor_control', { dir: 'C:/work/demo', action: 'pause' });
    expect(screen.getByText(/1\/2 verified/)).toBeInTheDocument();
  });

  it('renders active strategy, guidance, history, genome, benchmark, skills, strategies and episodes', async () => {
    render(<EvoPanel open onClose={vi.fn()} dir="C:/work/demo" threadId="thread-1" />);

    expect(await screen.findByRole('dialog', { name: 'EVO strategy' })).toBeInTheDocument();
    expect(await screen.findByText('Balanced default strategy.')).toBeInTheDocument();
    expect(screen.getAllByText('standard').length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText('careful-repair').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('2 / 3')).toBeInTheDocument();
    expect(screen.getByText('score 0.75')).toBeInTheDocument();
    expect(screen.getByText('Fix the parser')).toBeInTheDocument();
    expect(screen.getByText('cargo test passed')).toBeInTheDocument();
    expect(screen.getByText('Guidance sent to the model next run')).toBeInTheDocument();
    expect(screen.getByText(/Verify before finishing\./)).toBeInTheDocument();
    expect(screen.getByText('2 of 2 validated episodes')).toBeInTheDocument();
    expect(screen.getByText('Ready for promotion review')).toBeInTheDocument();
    expect(screen.getAllByText('insufficient validated episodes (1/2)').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/benchmark Δ \+0\.03/)).toBeInTheDocument();

    // Genome summary and benchmark evaluation are visible.
    expect(screen.getByLabelText('Agent genome')).toBeInTheDocument();
    expect(screen.getAllByText('inspect-then-edit').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/focused-files · max_tokens 24000/)).toBeInTheDocument();
    expect(screen.getByText(/parallel_tools=true · code_mode auto/)).toBeInTheDocument();
    expect(screen.getByText(/max_retries 1 · repair-in-place/)).toBeInTheDocument();
    expect(screen.getByText(/focused · full_suite_fallback=true/)).toBeInTheDocument();
    expect(screen.getByText(/default unset · fast unset · deep unset/)).toBeInTheDocument();
    expect(screen.getByLabelText('Benchmark evaluation')).toBeInTheDocument();
    expect(screen.getByText('promoted')).toBeInTheDocument();
    expect(screen.getByText(/benchmark 0.82 → 0.91/)).toBeInTheDocument();
    expect(screen.getByText('8 scenarios')).toBeInTheDocument();

    // Skills section lists mined skills with confidence and provenance count.
    expect(screen.getAllByText('verify-before-finish').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('Verify changes with concrete evidence before declaring done.')).toBeInTheDocument();
    expect(screen.getByText('conf 0.75')).toBeInTheDocument();
    expect(screen.getByText('sources 2')).toBeInTheDocument();

    expect(invokeMock).toHaveBeenCalledWith('evo_status', { dir: 'C:/work/demo' });
    expect(invokeMock).toHaveBeenCalledWith('evo_strategies', { dir: 'C:/work/demo' });
    expect(invokeMock).toHaveBeenCalledWith('evo_history', { dir: 'C:/work/demo', limit: 30 });
    expect(invokeMock).toHaveBeenCalledWith('evo_episodes', { dir: 'C:/work/demo', limit: 25 });
    expect(invokeMock).toHaveBeenCalledWith('evo_skills', { dir: 'C:/work/demo' });
  });

  it('shows bot scope and generation and shares a skill through evo_share_skill', async () => {
    const botStatus = {
      ...status,
      active: {
        ...standard,
        bot_id: 'bot-a',
        generation: 3,
        scope: 'C:/work/demo#bot:bot-a',
      },
      strategies: [standard, candidate],
    };
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'evo_status') return botStatus;
      if (cmd === 'evo_strategies') return [standard, candidate];
      if (cmd === 'evo_episodes') return [];
      if (cmd === 'evo_skills') return [skill];
      if (cmd === 'evo_share_skill') return { ...skill, shared: true, updated_at_ms: 9 };
      throw new Error(`unexpected command ${cmd}`);
    });
    render(<EvoPanel open onClose={vi.fn()} dir="C:/work/demo" botId="bot-a" />);
    await screen.findByText('Balanced default strategy.');
    expect(screen.getAllByText('gen 3').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('bot bot-a')).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('evo_skills', { dir: 'C:/work/demo', botId: 'bot-a' });

    const shareButton = await screen.findByRole('button', {
      name: 'Share skill verify-before-finish',
    });
    fireEvent.click(shareButton);
    expect(await screen.findByText('Shared skill verify-before-finish.')).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('evo_share_skill', {
      dir: 'C:/work/demo',
      skillId: 'sk1',
      targetBotIds: null,
    });
    await waitFor(() => expect(shareButton).toBeDisabled());
    expect(screen.getByText('Shared')).toBeInTheDocument();
    expect(screen.getAllByText('shared').length).toBeGreaterThanOrEqual(1);
  });

  it('runs evolve and rollback actions and refreshes', async () => {
    render(<EvoPanel open onClose={vi.fn()} dir="C:/work/demo" />);
    await screen.findByText('Balanced default strategy.');

    fireEvent.click(screen.getByRole('button', { name: /Run evolve/ }));
    expect(await screen.findByText("no promotion: active strategy 'standard' kept", { selector: '.haw-evo-note' })).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('evo_evolve', { dir: 'C:/work/demo' });

    await waitFor(() => expect(screen.getByRole('button', { name: /Run evolve/ })).not.toBeDisabled());
    fireEvent.click(screen.getByRole('button', { name: /Rollback/ }));
    const confirm = await screen.findByRole('alertdialog', { name: 'Confirm rollback' });
    expect(confirm).toHaveTextContent('Rollback to standard?');
    expect(confirm).toHaveTextContent('standard will be retired');
    expect(invokeMock).not.toHaveBeenCalledWith('evo_rollback', { dir: 'C:/work/demo' });
    fireEvent.click(screen.getByRole('button', { name: 'Confirm rollback' }));
    expect(await screen.findByText('Rolled back to standard.')).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('evo_rollback', { dir: 'C:/work/demo' });
  });

  it('shows a quiet error state when loading fails', async () => {
    invokeMock.mockRejectedValue(new Error('EVO database unavailable'));
    render(<EvoPanel open onClose={vi.fn()} dir="C:/work/demo" />);
    expect(await screen.findByRole('alert')).toHaveTextContent('EVO database unavailable');
    expect(screen.queryByText('Active strategy')).toBeNull();
  });

  it('falls back to dot scope and shows quiet empty history, episode and skill states', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'evo_status') {
        return {
          ...status,
          scope: '.',
          active: { ...standard, scope: '.' },
          strategies: [standard],
          benchmark: null,
          effective_guidance: undefined,
        };
      }
      if (cmd === 'evo_strategies') return [standard];
      if (cmd === 'evo_history') return [];
      if (cmd === 'evo_episodes') return [];
      if (cmd === 'evo_skills') return [];
      throw new Error(`unexpected command ${cmd}`);
    });
    render(<EvoPanel open onClose={vi.fn()} threadId="thread-empty" />);
    await screen.findByText('Balanced default strategy.');
    expect(invokeMock).toHaveBeenCalledWith('evo_status', { dir: '.' });
    expect(
      screen.getByText(/No strategy changes recorded yet\. EVO records a row/),
    ).toBeInTheDocument();
    expect(screen.getByText(/No episodes recorded for this scope yet\./)).toBeInTheDocument();
    expect(screen.getByText('No skills mined for this scope yet.')).toBeInTheDocument();
    expect(screen.getByText('project scope')).toBeInTheDocument();
  });

  it('shows a genome diff, marks episodes corrected and opens a linked thread', async () => {
    const onOpenThread = vi.fn();
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'evo_status') {
        return {
          ...status,
          previous: candidate,
          pending_proposals: 1,
          min_validated_episodes: 2,
        };
      }
      if (cmd === 'evo_strategies') return [standard, candidate];
      if (cmd === 'evo_history') {
        return [
          {
            ...historyEntry,
            verdict: 'promoted',
            reason: 'benchmark win: fitness 0.9100 vs baseline 0.8200',
            benchmark_verdict: 'promoted',
            validated_episodes: 2,
            generation: 2,
          },
        ];
      }
      if (cmd === 'evo_episodes') {
        return [
          { ...episode, outcome: 'false_completion' },
          { ...episode, id: 'ep2', session_id: 'sess-2', outcome: 'verified_success' },
        ];
      }
      if (cmd === 'evo_skills') return [];
      if (cmd === 'evo_intelligence') {
        return {
          scope: 'C:/work/demo',
          diagnostics: [],
          population: { generation: 1, size: 2, frontier: [], best_success: null, success_spread: 0 },
          frontier_members: [],
          experiments: [],
          proposals: [
            {
              id: 'prop-1',
              scope: 'C:/work/demo',
              kind: 'mutation',
              title: 'Tighten verification',
              rationale: 'Failure cluster',
              payload: {},
              status: 'pending',
              created_at_ms: 1,
              updated_at_ms: 2,
            },
          ],
          pending_jobs: 0,
          reports: {},
          judged_sessions: [],
        };
      }
      if (cmd === 'evo_record_outcome') {
        return { ...episode, outcome: 'user_corrected' };
      }
      throw new Error(`unexpected command ${cmd}: ${JSON.stringify(args ?? {})}`);
    });
    render(
      <EvoPanel
        open
        onClose={vi.fn()}
        dir="C:/work/demo"
        focus="history"
        onOpenThread={onOpenThread}
      />,
    );
    expect((await screen.findAllByText('careful-repair')).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('Changed rows are highlighted against the previous strategy.')).toBeInTheDocument();
    expect(screen.getByText(/was investigate-plan-small-steps/)).toBeInTheDocument();
    expect(screen.getByText(/Review only/)).toBeInTheDocument();
    expect(screen.getByText('Tighten verification')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Filter episodes by outcome'), {
      target: { value: 'false_completion' },
    });
    expect(screen.getAllByText('Fix the parser').length).toBe(1);
    fireEvent.change(screen.getByLabelText('Filter episodes by outcome'), {
      target: { value: 'all' },
    });

    fireEvent.click(screen.getAllByRole('button', { name: 'Open thread' })[0]);
    expect(onOpenThread).toHaveBeenCalledWith('thread-1', 'C:/work/demo');

    fireEvent.click(screen.getAllByRole('button', { name: 'Mark corrected' })[0]);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('evo_record_outcome', {
        dir: 'C:/work/demo',
        sessionId: 'sess-1',
        evidenceKey: 'user-corrected:ep1',
        verdict: 'user_corrected',
        category: null,
        model: null,
        detail: 'Marked corrected in the EVO panel.',
      }),
    );
    expect(await screen.findByText("Marked 'Fix the parser' as corrected.")).toBeInTheDocument();
  });
});
