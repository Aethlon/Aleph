import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import MessageList from '../MessageList';
import { useStore } from '../../../store';

vi.mock('../../../lib/api/harness', () => ({
  harnessProjectThread: vi.fn(async () => []),
}));

beforeEach(() => {
  useStore.setState({
    currentDir: 'C:/fixture-project',
    pilotChatHistory: [],
    pilotChatBusy: false,
    activeTask: null,
    harnessSessionId: null,
  });
});

describe('MessageList empty state', () => {
  it('shows one compact empty state without the duplicate no-tasks metadata', async () => {
    render(<MessageList />);

    expect(
      await screen.findByText('Describe a task — Haru plans it, then makes the changes.'),
    ).toBeInTheDocument();
    expect(screen.queryByText(/No tasks yet/)).toBeNull();
    expect(screen.getByRole('button', { name: /Explain project/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Find TODOs/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Commit msg/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Trace chat data/ })).toBeInTheDocument();
  });
});
