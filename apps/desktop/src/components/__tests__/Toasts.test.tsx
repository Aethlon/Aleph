import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { toastMock } = vi.hoisted(() => ({
  toastMock: {
    info: vi.fn(),
    error: vi.fn(),
    success: vi.fn(),
    dismiss: vi.fn(),
  },
}));

vi.mock('sonner', () => ({ toast: toastMock }));
vi.mock('../ui/sonner', () => ({ Toaster: () => <div data-testid="sonner-toaster" /> }));

import Toasts from '../Toasts';
import { useStore } from '../../store';

function notify(notifications: Array<{ id: string; message: string; type: 'info' | 'error' | 'success' }>) {
  act(() => useStore.setState({ notifications }));
}

describe('Toasts', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    notify([]);
  });

  afterEach(() => {
    cleanup();
    notify([]);
  });

  it('mounts the shadcn Sonner toaster', () => {
    render(<Toasts />);
    expect(screen.getByTestId('sonner-toaster')).toBeInTheDocument();
  });

  it('mirrors new store notifications into auto-dismissing Sonner toasts', () => {
    render(<Toasts />);
    act(() => {
      useStore.getState().addNotification('Saved', 'success');
      useStore.getState().addNotification('Could not save', 'error');
    });
    expect(toastMock.success).toHaveBeenCalledWith(
      'Saved',
      expect.objectContaining({ duration: 4500 }),
    );
    expect(toastMock.error).toHaveBeenCalledWith(
      'Could not save',
      expect.objectContaining({ duration: 8000 }),
    );
  });

  it('dismisses the matching toast when the store removes it', () => {
    render(<Toasts />);
    act(() => useStore.getState().addNotification('Saved', 'success'));
    const id = toastMock.success.mock.calls[0][1].id;
    act(() => useStore.getState().removeNotification(id));
    expect(toastMock.dismiss).toHaveBeenCalledWith(id);
  });

  it('bounds the store stack at addNotification time, evicting oldest non-errors', () => {
    const add = (message: string, type: 'info' | 'error' | 'success') =>
      act(() => useStore.getState().addNotification(message, type));
    add('Save failed', 'error');
    add('Indexing 1', 'info');
    add('Indexing 2', 'info');
    add('Indexing 3', 'info');
    expect(useStore.getState().notifications).toHaveLength(4);
    add('Indexing 4', 'info');
    expect(useStore.getState().notifications.map((n) => n.message)).toEqual([
      'Save failed',
      'Indexing 2',
      'Indexing 3',
      'Indexing 4',
    ]);
  });
});
