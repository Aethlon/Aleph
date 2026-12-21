import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { SupervisionBoard } from '../../../lib/api/supervision';
import type { SubAgentResult, SubAgentTurn } from '../../../lib/api/swarm';

vi.mock('../../../store/agentRunStore', () => ({
  useAgentRunStore: (selector: (state: { runs: unknown[]; approvals: unknown[] }) => unknown) =>
    selector({ runs: [], approvals: [] }),
}));

vi.mock('../../../components/agentic/AgentBot', () => ({
  default: () => null,
  agentBotRunState: () => 'idle',
}));

vi.mock('../../../packages/motion', () => ({
  Loader: () => null,
}));

vi.mock('../../../packages/agent-ui/approval/ToolApproval', () => ({
  ApprovalRow: () => null,
}));

vi.mock('../../../lib/api/supervision', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/supervision')>();
  return {
    ...actual,
    supervisionBoard: vi.fn(),
    supervisionInbox: vi.fn(),
  };
});

vi.mock('../../../lib/api/swarm', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/swarm')>();
  return {
    ...actual,
    getSubAgentResult: vi.fn(),
    getSubAgentTranscript: vi.fn(),
  };
});

import SupervisorPanel from '../SupervisorPanel';
import { supervisionBoard, supervisionInbox } from '../../../lib/api/supervision';
import { getSubAgentResult, getSubAgentTranscript } from '../../../lib/api/swarm';

const board = vi.mocked(supervisionBoard);
const inbox = vi.mocked(supervisionInbox);
const result = vi.mocked(getSubAgentResult);
const transcript = vi.mocked(getSubAgentTranscript);

function seededBoard(): SupervisionBoard {
  return {
    tasks: [
      {
        id: 'task-1',
        project_dir: 'C:/proj',
        parent_thread_id: 'thread-1',
        parent_run_id: 'run-1',
        title: 'Fix parser',
        description: 'Repair the parser edge case.',
        kind: 'edit',
        status: 'done',
        worktree: null,
        created_at_ms: 1,
        updated_at_ms: 2,
      },
    ],
    dispatches: [
      {
        id: 'dispatch-1',
        task_id: 'task-1',
        sub_agent_id: 'sub-1',
        worktree: null,
        status: 'completed',
        started_at_ms: 1,
        ended_at_ms: 2,
        summary: 'Parser repaired.',
        error: null,
        changed_files: ['src/parser.ts'],
      },
    ],
    messages: [],
    gates: [],
  };
}

function seededTurns(): SubAgentTurn[] {
  return [
    {
      seq: 1,
      role: 'user',
      content: 'Repair the parser edge case.',
      ts: 1_000,
    },
    {
      seq: 2,
      role: 'assistant',
      content: 'Checked the parser.',
      ts: 2_000,
      parts: {
        text: 'Checked the parser.',
        reasoning: 'The lexer drops the trailing token.',
        tools: [
          {
            call_id: 'call-1',
            name: 'read_file',
            status: 'ok',
            arguments: { path: 'src/parser.ts' },
            output: 'Tool read_file result:\nconst x = 1;',
          },
        ],
      },
    },
  ];
}

function seededResult(): SubAgentResult {
  return {
    success: true,
    output: 'Parser repaired.',
    summary: 'Parser repaired.',
    findings: [],
    modified_files: ['src/parser.ts'],
    turns_used: 2,
    time_ms: 1500,
    tokens_used: 120,
  };
}

beforeEach(() => {
  board.mockReset();
  inbox.mockReset();
  result.mockReset();
  transcript.mockReset();
  board.mockResolvedValue(seededBoard());
  inbox.mockResolvedValue([]);
  result.mockResolvedValue(seededResult());
  transcript.mockResolvedValue(seededTurns());
});

describe('Supervisor worker thread', () => {
  it('opens a task as a chat transcript and returns to the board', async () => {
    render(<SupervisorPanel projectDir="C:/proj" />);

    const open = await screen.findByRole('button', { name: 'View thread for Fix parser' });
    fireEvent.click(open);

    expect(await screen.findByText('Transcript')).toBeTruthy();
    expect(transcript).toHaveBeenCalledWith('C:/proj', 'sub-1');

    // Persisted turns render as chat bubbles with reasoning and tool rows.
    expect(await screen.findByText('Checked the parser.')).toBeTruthy();
    expect(screen.getAllByText('Repair the parser edge case.').length).toBeGreaterThan(0);
    expect(screen.getByText('The lexer drops the trailing token.')).toBeTruthy();
    expect(screen.getByText('read_file')).toBeTruthy();
    expect(screen.getByText(/const x = 1;/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Back to tasks' }));
    await waitFor(() => {
      expect(screen.queryByText('Transcript')).toBeNull();
    });
    expect(screen.getByText('Fix parser')).toBeTruthy();
  });
});
