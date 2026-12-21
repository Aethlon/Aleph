import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { toastMock } = vi.hoisted(() => ({
  toastMock: {
    error: vi.fn(),
    info: vi.fn(),
    success: vi.fn(),
    dismiss: vi.fn(),
  },
}));

vi.mock('sonner', () => ({ toast: toastMock }));

import { globalEventBus } from '../../lib/agent/stream/event-bus';
import {
  NOTIFICATIONS_BOOTED_AT_MS,
  completionNotificationKey,
  hasSeenNotification,
  playCompletionChime,
} from '../../lib/completionAlerts';
import { useCompletionAlerts } from '../useCompletionAlerts';

vi.mock('../../lib/completionAlerts', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/completionAlerts')>();
  return {
    ...actual,
    playCompletionChime: vi.fn(),
    showCompletionNotification: vi.fn().mockResolvedValue(undefined),
    readCompletionSound: () => true,
    readCompletionNotifications: () => true,
  };
});

const chime = vi.mocked(playCompletionChime);

let unmounts: Array<() => void> = [];

function mount() {
  const { unmount } = renderHook(() => useCompletionAlerts());
  unmounts.push(unmount);
  return unmount;
}

function emitFinish(overrides: Record<string, unknown> = {}) {
  act(() => {
    globalEventBus.emit('session.finish', {
      session_id: 'sess-1',
      summary: 'All done.',
      __haru_seq: 101,
      __haru_ts: Date.now(),
      ...overrides,
    });
  });
}

function emitError(overrides: Record<string, unknown> = {}) {
  act(() => {
    globalEventBus.emit('session.error', {
      session_id: 'sess-1',
      message: 'Boom.',
      __haru_seq: 201,
      __haru_ts: Date.now(),
      ...overrides,
    });
  });
}

describe('useCompletionAlerts', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    unmounts = [];
  });

  afterEach(() => {
    for (const unmount of unmounts) unmount();
    unmounts = [];
    cleanup();
  });

  it('stays quiet on a live session.finish', () => {
    mount();
    emitFinish();
    expect(chime).not.toHaveBeenCalled();
    expect(toastMock.error).not.toHaveBeenCalled();
  });

  it('suppresses a boot replay of durable history and marks it seen', () => {
    mount();
    const replayTs = NOTIFICATIONS_BOOTED_AT_MS - 3_600_000;
    emitError({ __haru_seq: 55, __haru_ts: replayTs });
    expect(toastMock.error).not.toHaveBeenCalled();
    expect(chime).not.toHaveBeenCalled();

    const key = completionNotificationKey({
      outcome: 'error',
      sessionId: 'sess-1',
      seq: 55,
      tsMs: replayTs,
      body: 'Boom.',
    });
    expect(hasSeenNotification(key)).toBe(true);
  });

  it('shows the same terminal sequence once, however often it is delivered', () => {
    mount();
    emitError();
    emitError();
    emitError({ __haru_seq: 201 });
    expect(toastMock.error).toHaveBeenCalledTimes(1);
  });

  it('alerts again for a genuinely new run of the same session', () => {
    mount();
    emitError({ __haru_seq: 201 });
    emitError({ __haru_seq: 202 });
    expect(toastMock.error).toHaveBeenCalledTimes(2);
  });

  it('keeps dismissal settled across a remount (next launch)', () => {
    const first = mount();
    emitError();
    expect(toastMock.error).toHaveBeenCalledTimes(1);

    first();
    unmounts = unmounts.filter((fn) => fn !== first);

    mount();
    emitError();
    expect(toastMock.error).toHaveBeenCalledTimes(1);
  });

  it('alerts on a live session.error as an auto-dismissing Sonner toast', () => {
    mount();
    emitError();
    expect(chime).toHaveBeenCalledWith(false);
    expect(toastMock.error).toHaveBeenCalledTimes(1);
    const [title, options] = toastMock.error.mock.calls[0];
    expect(title).toBe('Agent run failed');
    expect(options).toMatchObject({ description: 'Boom.', duration: 6500 });
  });
});
