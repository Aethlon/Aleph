import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('../../../lib/transport/cloud', () => ({
  createCloudTransport: () => ({ invoke: invokeMock }),
}));

import { CloudAutomations, cloudAutomationClient } from '../CloudAutomations';

const AUTOMATIONS = [
  {
    id: 'automation-1',
    name: 'Daily triage',
    prompt: 'Check the queue',
    bot_id: 'bot-1',
    interval_minutes: 60,
    enabled: true,
    next_run_at: null,
    last_run_at: '2026-12-20T10:00:00Z',
    latest_run: { id: 'run-1', status: 'completed', thread_id: 'thread-1' },
  },
];

const BOTS = [
  { id: 'bot-1', name: 'Nova' },
  { id: 'bot-2', name: '' },
];

beforeEach(() => {
  invokeMock.mockReset();
});

afterEach(() => {
  cleanup();
});

describe('cloudAutomationClient', () => {
  it('lists automations from the native response and maps crew from bot_list', async () => {
    invokeMock.mockResolvedValueOnce({ automations: AUTOMATIONS });
    await expect(cloudAutomationClient.list()).resolves.toEqual(AUTOMATIONS);
    expect(invokeMock).toHaveBeenLastCalledWith('automation_list');

    invokeMock.mockResolvedValueOnce(BOTS);
    await expect(cloudAutomationClient.crew()).resolves.toEqual([
      { id: 'bot-1', name: 'Nova' },
      { id: 'bot-2', name: 'bot-2' },
    ]);
    expect(invokeMock).toHaveBeenLastCalledWith('bot_list');
  });

  it('routes create, update, run and delete through the native cloud bridge', async () => {
    const createInput = {
      name: 'Daily triage',
      prompt: 'Check the queue',
      bot_id: 'bot-1',
      interval_minutes: null,
      enabled: true,
    };
    invokeMock.mockResolvedValue(undefined);
    await cloudAutomationClient.create(createInput);
    expect(invokeMock).toHaveBeenLastCalledWith('automation_create', { input: createInput });

    await cloudAutomationClient.update('automation-1', { enabled: false });
    expect(invokeMock).toHaveBeenLastCalledWith('automation_update', {
      automationId: 'automation-1',
      input: { enabled: false },
    });

    const requestId = '0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f';
    await cloudAutomationClient.run('automation-1', requestId);
    expect(invokeMock).toHaveBeenLastCalledWith('automation_run', {
      automationId: 'automation-1',
      requestId,
    });

    await cloudAutomationClient.delete('automation-1');
    expect(invokeMock).toHaveBeenLastCalledWith('automation_delete', {
      automationId: 'automation-1',
    });
  });
});

describe('CloudAutomations view', () => {
  it('renders automations in a minimal table and opens the latest thread', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'automation_list') return { automations: AUTOMATIONS };
      if (command === 'bot_list') return BOTS;
      return undefined;
    });
    const onOpenThread = vi.fn();
    render(<CloudAutomations onOpenThread={onOpenThread} />);

    expect(await screen.findByText('Daily triage')).toBeInTheDocument();
    expect(screen.getByRole('table')).toBeInTheDocument();
    expect(screen.getByText('Nova')).toBeInTheDocument();
    expect(screen.getByText('Every hour')).toBeInTheDocument();
    expect(screen.getByText('Completed')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /^Open$/ }));
    expect(onOpenThread).toHaveBeenCalledWith('thread-1');
  });

  it('opens the new automation form from the + button', async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === 'automation_list') return { automations: AUTOMATIONS };
      if (command === 'bot_list') return BOTS;
      return undefined;
    });
    render(<CloudAutomations onOpenThread={vi.fn()} />);
    await screen.findByText('Daily triage');

    fireEvent.click(screen.getByRole('button', { name: /New automation/i }));
    await waitFor(() =>
      expect(screen.getByRole('dialog', { name: 'New automation' })).toBeInTheDocument(),
    );
    expect(screen.getByPlaceholderText('Daily triage')).toBeInTheDocument();
  });
});
