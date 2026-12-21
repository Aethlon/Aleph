import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { todoListMock } = vi.hoisted(() => ({ todoListMock: vi.fn() }));

vi.mock('../../../lib/api/todos', () => ({
  todoList: todoListMock,
}));

import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import TodoPanel from '../TodoPanel';

const items = [
  { id: 't1', content: 'Read the parser', status: 'completed' as const },
  { id: 't2', content: 'Fix the bug', status: 'in_progress' as const },
  { id: 't3', content: 'Run tests', status: 'pending' as const },
];

beforeEach(() => {
  todoListMock.mockReset();
  todoListMock.mockResolvedValue(items);
});

afterEach(() => {
  cleanup();
  globalEventBus.clear();
});

describe('TodoPanel', () => {
  it('loads the session checklist and shows progress and statuses', async () => {
    render(<TodoPanel dir="C:/work/demo" sessionId="sess-1" />);
    expect(await screen.findByLabelText('Live todo list')).toBeInTheDocument();
    expect(screen.getByText('Read the parser')).toBeInTheDocument();
    expect(screen.getByText('Fix the bug')).toBeInTheDocument();
    expect(screen.getByText('Run tests')).toBeInTheDocument();
    expect(screen.getByText('1/3')).toBeInTheDocument();
    expect(todoListMock).toHaveBeenCalledWith('C:/work/demo', 'sess-1');
  });

  it('updates live from session.todos.updated and ignores other sessions', async () => {
    render(<TodoPanel dir="C:/work/demo" sessionId="sess-1" sessionIds={['sess-0', 'sess-1']} />);
    await screen.findByLabelText('Live todo list');

    act(() => {
      globalEventBus.emit('session.todos.updated', {
        session_id: 'other-session',
        items: [{ id: 'x', content: 'Ignore me', status: 'pending' }],
      });
    });
    expect(screen.queryByText('Ignore me')).toBeNull();

    act(() => {
      globalEventBus.emit('session.todos.updated', {
        session_id: 'sess-1',
        items: [
          { id: 't1', content: 'Read the parser', status: 'completed' },
          { id: 't2', content: 'Fix the bug', status: 'completed' },
          { id: 't3', content: 'Run tests', status: 'in_progress' },
        ],
      });
    });
    await waitFor(() => expect(screen.getByText('2/3')).toBeInTheDocument());
    expect(screen.getByText('Run tests')).toBeInTheDocument();
  });

  it('renders nothing when the session has no checklist and collapses on click', async () => {
    todoListMock.mockResolvedValueOnce([]);
    const { container } = render(<TodoPanel dir="C:/work/demo" sessionId="empty" />);
    await waitFor(() => expect(todoListMock).toHaveBeenCalled());
    expect(container.querySelector('.haw-todo')).toBeNull();

    cleanup();
    todoListMock.mockResolvedValueOnce(items);
    render(<TodoPanel dir="C:/work/demo" sessionId="sess-1" />);
    await screen.findByLabelText('Live todo list');
    fireEvent.click(screen.getByRole('button', { name: 'Collapse todo list' }));
    expect(screen.queryByText('Fix the bug')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Expand todo list' }));
    expect(screen.getByText('Fix the bug')).toBeInTheDocument();
  });
});
