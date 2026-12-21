import { act, cleanup, render } from '@testing-library/react';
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
vi.mock('../../components/ui/sonner', () => ({ Toaster: () => null }));

import { useAgentWindowStore } from '../agentStore';
import SyncNoteToast from '../SyncNoteToast';

describe('SyncNoteToast', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    useAgentWindowStore.setState({ syncNote: null, syncNoteTs: 0 });
  });

  afterEach(() => {
    cleanup();
    useAgentWindowStore.setState({ syncNote: null, syncNoteTs: 0 });
  });

  it('shows a sync note once as an auto-dismissing Sonner toast and does not repeat on remount', () => {
    const first = render(<SyncNoteToast />);
    act(() => useAgentWindowStore.getState().showSyncNote('Could not steer: offline'));
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.info.mock.calls[0];
    expect(title).toBe('Update from Aleph');
    expect(options).toMatchObject({
      description: 'Could not steer: offline',
      duration: 6000,
    });

    first.unmount();
    render(<SyncNoteToast />);
    expect(toastMock.info).toHaveBeenCalledTimes(1);
  });

  it('updates the same toast id for an identical repeated note', () => {
    render(<SyncNoteToast />);
    act(() => useAgentWindowStore.getState().showSyncNote('First failure'));
    act(() => {
      useAgentWindowStore.setState({
        syncNote: 'First failure',
        syncNoteTs: Date.now() + 1_000,
      });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(2);
    expect(toastMock.info.mock.calls[0][1].id).toBe(toastMock.info.mock.calls[1][1].id);
  });

  it('shows a genuinely new note as its own toast', () => {
    render(<SyncNoteToast />);
    act(() => useAgentWindowStore.getState().showSyncNote('First failure'));
    act(() => {
      useAgentWindowStore.setState({
        syncNote: 'Second failure',
        syncNoteTs: Date.now() + 1_000,
      });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(2);
    expect(toastMock.info.mock.calls[0][1].id).not.toBe(toastMock.info.mock.calls[1][1].id);
  });
});
