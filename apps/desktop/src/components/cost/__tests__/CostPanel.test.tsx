/**
 * Cost panel - error states.
 *
 * Four commands feed this panel and any of them can reject. The contract under
 * test is that a rejection is *visible*: an alert carrying the backend's own
 * text, next to the sections that did load. A silently empty panel here would
 * read as "you have spent nothing", which is the worst possible thing for a
 * cost surface to imply.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  getCostDailySummary: vi.fn(),
  getCostSummary: vi.fn(),
  getBudgetStatus: vi.fn(),
  getContextUsageLog: vi.fn(),
  setCostBudget: vi.fn(),
  harnessProjectThread: vi.fn(),
}));

vi.mock('../../../lib/api/cost', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../lib/api/cost')>()),
  getCostDailySummary: h.getCostDailySummary,
  getCostSummary: h.getCostSummary,
  getBudgetStatus: h.getBudgetStatus,
  getContextUsageLog: h.getContextUsageLog,
  setCostBudget: h.setCostBudget,
}));

vi.mock('../../../lib/api/harness', () => ({ harnessProjectThread: h.harnessProjectThread }));

import CostPanel from '../CostPanel';
import type { BudgetStatus, CostSummary } from '../../../lib/api/cost';

const DIR = 'C:/proj';

function summary(over: Partial<CostSummary> = {}): CostSummary {
  return {
    total_cost_usd: 1.25,
    total_tokens: 12_000,
    input_tokens: 9_000,
    output_tokens: 3_000,
    cached_tokens: 1_500,
    message_count: 8,
    avg_cost_per_message: 0.15625,
    tool_calls_count: 14,
    ...over,
  };
}

function budget(over: Partial<BudgetStatus> = {}): BudgetStatus {
  return {
    within_budget: true,
    spent_usd: 1.25,
    remaining_usd: 18.75,
    spent_tokens: 12_000,
    remaining_tokens: 88_000,
    alert_triggered: false,
    ...over,
  };
}

function usageRow(over: Record<string, unknown> = {}) {
  return {
    id: 1,
    session_id: 'sess-a',
    message_index: 0,
    system_tokens: 0,
    dependency_map_tokens: 0,
    symbol_sig_tokens: 0,
    memory_tokens: 0,
    file_content_tokens: 0,
    conversation_tokens: 0,
    input_tokens: 1000,
    output_tokens: 200,
    cached_tokens: 100,
    reasoning_tokens: 0,
    cost_usd: 0.4,
    model: 'claude',
    provider: 'anthropic',
    retrieval_ms: 10,
    llm_ms: 90,
    total_ms: 100,
    tool_calls_count: 2,
    tool_calls_cost_usd: 0.01,
    answerability_score: 0,
    quality_score: 0,
    created_at: 1_700_000_000,
    ...over,
  };
}

beforeEach(() => {
  h.getCostDailySummary.mockReset().mockResolvedValue(summary());
  h.getCostSummary.mockReset().mockResolvedValue(summary({ total_cost_usd: 0.4, message_count: 2 }));
  h.getBudgetStatus.mockReset().mockResolvedValue(budget());
  h.getContextUsageLog.mockReset().mockResolvedValue([usageRow()]);
  h.setCostBudget.mockReset().mockResolvedValue(undefined);
  h.harnessProjectThread.mockReset().mockResolvedValue([
    { task_seq: 1, session_id: 'sess-a', goal: 'Ship the cost panel', status: 'done', started_at_ms: 1, ended_at_ms: 2, turns_used: 3, files_changed: [], messages: [] },
  ]);
});

describe('CostPanel - happy path', () => {
  it('renders the headline spend, the ceiling bar, and the session rows', async () => {
    render(<CostPanel dir={DIR} />);
    expect(await screen.findByText('Today, all sessions')).toBeInTheDocument();
    expect(screen.getByText('$1.25')).toBeInTheDocument();
    // Once in the summary grid, once in the per-call tail.
    expect(screen.getAllByText('12.0K').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/of \$20\.00/)).toBeInTheDocument();
    expect(await screen.findByText('Ship the cost panel')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('says there is no ceiling when the backend returns its unlimited sentinel', async () => {
    h.getBudgetStatus.mockResolvedValue({
      within_budget: true,
      spent_usd: 0,
      remaining_usd: 1.7976931348623157e308,
      spent_tokens: 0,
      // The nearest double to `usize::MAX`, i.e. what JSON.parse actually
      // produces for the wire value. See `costSelectors.test.ts`.
      remaining_tokens: 18446744073709552000,
      alert_triggered: false,
    });
    render(<CostPanel dir={DIR} />);
    expect(await screen.findByText('No spend ceiling')).toBeInTheDocument();
    expect(screen.getByText(/not stopping at any spend limit/)).toBeInTheDocument();
    // The sentinel must not become an infinite progress bar.
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
  });

  it('shows an empty state instead of a zeroed table when nothing is recorded', async () => {
    h.getCostDailySummary.mockResolvedValue(summary({ total_cost_usd: 0, message_count: 0, total_tokens: 0 }));
    h.getContextUsageLog.mockResolvedValue([]);
    h.harnessProjectThread.mockResolvedValue([]);
    render(<CostPanel dir={DIR} />);
    expect(
      await screen.findByText('No model calls have been recorded for this project today.'),
    ).toBeInTheDocument();
  });
});

describe('CostPanel - every command failure renders a real error state', () => {
  it('surfaces a rejected daily summary with the backend text, and keeps the rest', async () => {
    h.getCostDailySummary.mockRejectedValue(new Error('get_cost_summary join failed: task panicked'));
    render(<CostPanel dir={DIR} />);
    const alert = await screen.findByText('Could not read the cost summary for this project.');
    expect(alert).toBeInTheDocument();
    expect(screen.getByText(/get_cost_summary join failed/)).toBeInTheDocument();
    // The budget section still loaded - one rejection must not blank the panel.
    expect(screen.getByText(/of \$20\.00/)).toBeInTheDocument();
  });

  it('surfaces a rejected budget read as a warning, not a crash', async () => {
    h.getBudgetStatus.mockRejectedValue(new Error('get_budget_status join failed'));
    render(<CostPanel dir={DIR} />);
    expect(await screen.findByText('Could not read the spend ceiling.')).toBeInTheDocument();
    expect(screen.getByText(/get_budget_status join failed/)).toBeInTheDocument();
    expect(screen.getByText('Today, all sessions')).toBeInTheDocument();
  });

  it('surfaces a rejected usage log without hiding the summary', async () => {
    h.getContextUsageLog.mockRejectedValue(new Error('no such table: context_usage_log'));
    render(<CostPanel dir={DIR} />);
    expect(await screen.findByText('Could not read the per-call usage log.')).toBeInTheDocument();
    expect(screen.getByText(/no such table: context_usage_log/)).toBeInTheDocument();
    expect(screen.getByText('$1.25')).toBeInTheDocument();
  });

  it('surfaces a rejected project thread', async () => {
    h.harnessProjectThread.mockRejectedValue(new Error('harness_project_thread join failed'));
    render(<CostPanel dir={DIR} />);
    await waitFor(() => {
      expect(screen.getByText('$1.25')).toBeInTheDocument();
    });
    // No session rows, but the log table still renders - not a blank panel.
    expect(screen.getByText('Last 1 calls')).toBeInTheDocument();
  });

  it('marks a single unreadable session slice as unavailable instead of dropping the row', async () => {
    h.getCostSummary.mockRejectedValue(new Error('get_cost_summary join failed'));
    render(<CostPanel dir={DIR} />);
    expect(await screen.findByText('Ship the cost panel')).toBeInTheDocument();
    expect(screen.getByText('unavailable')).toBeInTheDocument();
  });

  it('surfaces a rejected budget write inline on the form', async () => {
    const user = userEvent.setup();
    h.setCostBudget.mockRejectedValue(new Error('set_cost_budget failed: database is locked'));
    render(<CostPanel dir={DIR} />);
    await user.click(await screen.findByTitle('Change the spend ceiling'));
    await user.type(screen.getByPlaceholderText('20'), '25');
    await user.click(screen.getByTitle('Save the spend ceiling'));
    expect(await screen.findByText(/set_cost_budget failed/)).toBeInTheDocument();
  });

  it('validates the ceiling before it ever reaches the command', async () => {
    const user = userEvent.setup();
    render(<CostPanel dir={DIR} />);
    await user.click(await screen.findByTitle('Change the spend ceiling'));
    await user.click(screen.getByTitle('Save the spend ceiling'));
    expect(await screen.findByText('Enter a spend ceiling in dollars, greater than zero.')).toBeInTheDocument();
    expect(h.setCostBudget).not.toHaveBeenCalled();
  });

  it('saves a valid ceiling through the real command', async () => {
    const user = userEvent.setup();
    h.setCostBudget.mockResolvedValue(undefined);
    render(<CostPanel dir={DIR} />);
    await user.click(await screen.findByTitle('Change the spend ceiling'));
    await user.type(screen.getByPlaceholderText('20'), '50');
    await user.click(screen.getByTitle('Save the spend ceiling'));
    await waitFor(() => {
      expect(h.setCostBudget).toHaveBeenCalledWith({
        dir: DIR,
        scope: 'project',
        maxCostUsd: 50,
        maxTokens: null,
        alertThresholdPct: 80,
      });
    });
  });

  it('scopes the budget key to the session in a session view', async () => {
    const user = userEvent.setup();
    h.setCostBudget.mockResolvedValue(undefined);
    render(<CostPanel dir={DIR} sessionId="sess-7" sessionTitle="Refactor auth" />);
    expect(await screen.findByText('Cost — Refactor auth')).toBeInTheDocument();
    await user.click(screen.getByTitle('Change the spend ceiling'));
    await user.type(screen.getByPlaceholderText('20'), '5');
    await user.click(screen.getByTitle('Save the spend ceiling'));
    await waitFor(() => {
      expect(h.setCostBudget).toHaveBeenCalledWith(expect.objectContaining({ scope: 'session:sess-7' }));
    });
  });
});
