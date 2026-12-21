import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { listenMock, unlistenMock, toastMock } = vi.hoisted(() => ({
  listenMock: vi.fn(),
  unlistenMock: vi.fn(),
  toastMock: {
    info: vi.fn(),
    error: vi.fn(),
    success: vi.fn(),
    dismiss: vi.fn(),
  },
}));

vi.mock('../../../lib/transport', () => ({
  listen: listenMock,
}));
vi.mock('sonner', () => ({ toast: toastMock }));

import { resetEvoStoreForTests, useEvoStore } from '../evoStore';
import {
  EVO_STRATEGY_UPDATED_EVENT,
  evoNotificationKey,
  formatEvoNotification,
  useEvoNotifications,
} from '../useEvoNotifications';

let emit: ((payload: unknown) => void) | null = null;

beforeEach(() => {
  emit = null;
  listenMock.mockReset();
  unlistenMock.mockReset();
  vi.clearAllMocks();
  resetEvoStoreForTests();
  listenMock.mockImplementation(async (_name: string, cb: (payload: unknown) => void) => {
    emit = cb;
    return unlistenMock;
  });
});

afterEach(() => {
  cleanup();
  resetEvoStoreForTests();
});

describe('EVO notification formatting', () => {
  it('formats strategy changes and ignores non-change reports', () => {
    expect(
      formatEvoNotification({
        scope: 'C:/work/HARU',
        kind: 'promoted',
        strategy_name: 'careful-repair',
      }),
    ).toBe('EVO promoted careful-repair for HARU');
    expect(
      formatEvoNotification({
        kind: 'rolled_back',
        strategy_name: 'standard',
      }),
    ).toBe('EVO rolled back to standard');
    expect(
      formatEvoNotification({
        kind: 'auto_rollback',
        strategy_name: 'standard',
      }),
    ).toBe('EVO auto-rolled back to standard');
    expect(
      formatEvoNotification({
        kind: 'rejected',
        strategy_name: 'standard',
        message: 'no promotion',
      }),
    ).toBeNull();
    expect(
      formatEvoNotification({
        kind: 'episode_recorded',
        strategy_name: 'standard',
      }),
    ).toBeNull();
    expect(formatEvoNotification(null)).toBeNull();
  });

  it('uses ids as fallback and handles the dot scope fallback', () => {
    expect(
      formatEvoNotification({ kind: 'promoted', strategy_id: 'strat-1', scope: '.' }),
    ).toBe('EVO promoted strat-1');
    expect(evoNotificationKey({ kind: 'rejected', scope: 'x' })).toBeNull();
    expect(
      evoNotificationKey({
        __haru_seq: 12,
        kind: 'promoted',
        strategy_id: 'strat-1',
      }),
    ).toBe('seq:12');
  });
});

describe('useEvoNotifications', () => {
  it('listens once, records strategy changes and pushes a notice with View EVO action', async () => {
    const { unmount } = renderHook(() => useEvoNotifications());
    await waitFor(() => expect(listenMock).toHaveBeenCalledWith(
      EVO_STRATEGY_UPDATED_EVENT,
      expect.any(Function),
    ));
    expect(EVO_STRATEGY_UPDATED_EVENT).toBe('evo.strategy.updated');
    expect(emit).not.toBeNull();

    act(() => {
      emit?.({
        scope: 'C:/work/HARU',
        kind: 'promoted',
        strategy_id: 's2',
        strategy_name: 'careful-repair',
        previous_strategy_id: 's1',
        previous_strategy_name: 'standard',
        timestamp_ms: 100,
      });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.info.mock.calls[0];
    expect(title).toBe('EVO updated instructions');
    expect(options.description).toBe('EVO promoted careful-repair for HARU');
    expect(options.action?.label).toBe('View EVO');
    expect(options.duration).toBe(8000);
    expect(useEvoStore.getState().lastChange?.strategy_name).toBe('careful-repair');
    expect(useEvoStore.getState().lastChangeKey).toBeTruthy();

    // The action opens the shared panel at the history timeline.
    act(() => {
      options.action?.onClick();
    });
    expect(useEvoStore.getState().panel).toMatchObject({
      dir: 'C:/work/HARU',
      focus: 'history',
    });

    // The same payload delivered twice is deduped.
    act(() => {
      emit?.({
        scope: 'C:/work/HARU',
        kind: 'promoted',
        strategy_id: 's2',
        strategy_name: 'careful-repair',
        previous_strategy_id: 's1',
        previous_strategy_name: 'standard',
        timestamp_ms: 100,
      });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(1);

    act(() => {
      emit?.({ kind: 'rejected', scope: 'C:/work/HARU', strategy_name: 'standard', timestamp_ms: 150 });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(1);
    expect(useEvoStore.getState().revision).toBe(2);

    act(() => {
      emit?.({ kind: 'rolled_back', strategy_name: 'standard', timestamp_ms: 200 });
    });
    expect(toastMock.info).toHaveBeenCalledTimes(2);
    expect(toastMock.info.mock.calls[1][1].description).toBe('EVO rolled back to standard');

    unmount();
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });

  it('stays quiet when the transport cannot listen', async () => {
    listenMock.mockRejectedValueOnce(new Error('no tauri'));
    const { unmount } = renderHook(() => useEvoNotifications());
    await waitFor(() => expect(listenMock).toHaveBeenCalled());
    expect(toastMock.info).not.toHaveBeenCalled();
    unmount();
  });
});
