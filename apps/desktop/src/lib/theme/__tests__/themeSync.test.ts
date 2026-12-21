import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  clearQueuedTheme,
  createThemeSyncController,
  readQueuedTheme,
  themeSyncQueueKey,
  writeQueuedTheme,
} from '../themeSync';

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  localStorage.clear();
});

describe('theme sync controller', () => {
  it('adopts a saved dashboard theme on login without writing back', async () => {
    let local = 'crew';
    const apply = vi.fn((theme: string) => {
      local = theme;
    });
    const getRemote = vi.fn().mockResolvedValue({ theme: 'nord', updatedAt: '2026-12-19T12:00:00Z' });
    const putRemote = vi.fn();

    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();

    expect(getRemote).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith('nord');
    expect(putRemote).not.toHaveBeenCalled();
    expect(local).toBe('nord');
  });

  it('seeds an empty account from the local built-in theme after GET', async () => {
    const local = 'sand';
    const apply = vi.fn();
    const getRemote = vi.fn().mockResolvedValue({ theme: null, updatedAt: null });
    const putRemote = vi.fn().mockResolvedValue({ theme: 'sand', updatedAt: 'now' });

    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();

    expect(getRemote).toHaveBeenCalledTimes(1);
    expect(putRemote).toHaveBeenCalledWith('sand');
    expect(apply).not.toHaveBeenCalled();
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('queues a local change per user and clears it after a successful PUT', async () => {
    const local = 'crew';
    const putRemote = vi.fn().mockResolvedValue({ theme: 'nord', updatedAt: 'now' });
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: vi.fn(),
      getRemoteTheme: vi.fn(),
      putRemoteTheme: putRemote,
    });

    controller.notifyLocalTheme('nord');
    expect(readQueuedTheme('user-1')?.theme).toBe('nord');
    expect(localStorage.getItem(themeSyncQueueKey('user-1'))).toBeTruthy();
    expect(localStorage.getItem(themeSyncQueueKey('user-2'))).toBeNull();

    await flush();
    expect(putRemote).toHaveBeenCalledWith('nord');
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('keeps an offline local change queued and retries it on reconcile', async () => {
    const local = 'crew';
    const putRemote = vi
      .fn()
      .mockRejectedValueOnce(new Error('offline'))
      .mockResolvedValueOnce({ theme: 'nord', updatedAt: 'now' });
    const getRemote = vi.fn();
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: vi.fn(),
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
      now: () => 123,
    });

    controller.notifyLocalTheme('nord');
    await flush();
    expect(putRemote).toHaveBeenCalledTimes(1);
    expect(readQueuedTheme('user-1')).toEqual({ theme: 'nord', queuedAt: 123 });

    // A pending offline change wins over the dashboard value on the next focus.
    await controller.reconcile();
    expect(putRemote).toHaveBeenCalledTimes(2);
    expect(getRemote).not.toHaveBeenCalled();
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('never flushes another user queue', async () => {
    writeQueuedTheme('alice', { theme: 'dracula', queuedAt: 1 });
    let local = 'crew';
    const apply = vi.fn((theme: string) => {
      local = theme;
    });
    const putRemote = vi.fn();
    const controller = createThemeSyncController({
      userId: 'bob',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: vi.fn().mockResolvedValue({ theme: 'sand', updatedAt: 'now' }),
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();

    expect(apply).toHaveBeenCalledWith('sand');
    expect(putRemote).not.toHaveBeenCalled();
    expect(readQueuedTheme('alice')).toEqual({ theme: 'dracula', queuedAt: 1 });
  });

  it('preserves custom themes and keeps them out of the queue', async () => {
    const local = 'custom-dark';
    const getRemote = vi.fn();
    const putRemote = vi.fn();
    const apply = vi.fn();
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();
    controller.notifyLocalTheme('custom-dark');
    controller.notifyLocalTheme('custom-light');
    await flush();

    expect(getRemote).not.toHaveBeenCalled();
    expect(apply).not.toHaveBeenCalled();
    expect(putRemote).not.toHaveBeenCalled();
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('ignores invalid dashboard themes and does not echo an unchanged theme', async () => {
    let local = 'crew';
    const apply = vi.fn((theme: string) => {
      local = theme;
    });
    const putRemote = vi.fn();
    const getRemote = vi
      .fn()
      .mockResolvedValueOnce({ theme: 'not-a-real-theme', updatedAt: 'now' })
      .mockResolvedValueOnce({ theme: 'sand', updatedAt: 'now' })
      .mockResolvedValueOnce({ theme: 'sand', updatedAt: 'now' });
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();
    expect(apply).not.toHaveBeenCalled();
    expect(local).toBe('crew');

    await controller.reconcile();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith('sand');

    await controller.reconcile();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(putRemote).not.toHaveBeenCalled();
  });

  it('does not apply a stale GET response when a local change arrives mid-flight', async () => {
    const local = 'crew';
    const remote = deferred<{ theme: string | null; updatedAt: string | null }>();
    const apply = vi.fn();
    const putRemote = vi.fn().mockResolvedValue({ theme: 'nord', updatedAt: 'now' });
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: apply,
      getRemoteTheme: () => remote.promise,
      putRemoteTheme: putRemote,
    });

    const first = controller.reconcile();
    controller.notifyLocalTheme('nord');
    expect(readQueuedTheme('user-1')?.theme).toBe('nord');

    remote.resolve({ theme: 'sand', updatedAt: 'now' });
    await first;
    await flush();

    expect(apply).not.toHaveBeenCalled();
    expect(putRemote).toHaveBeenCalledWith('nord');
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('does not create a pending overwrite when the initial seed PUT fails', async () => {
    const local = 'sand';
    const getRemote = vi.fn().mockResolvedValue({ theme: null, updatedAt: null });
    const putRemote = vi.fn().mockRejectedValueOnce(new Error('offline'));
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => local,
      applyLocalTheme: vi.fn(),
      getRemoteTheme: getRemote,
      putRemoteTheme: putRemote,
    });

    await controller.reconcile();

    expect(putRemote).toHaveBeenCalledWith('sand');
    expect(readQueuedTheme('user-1')).toBeNull();
  });

  it('stops after dispose and tolerates corrupted queue entries', async () => {
    localStorage.setItem(themeSyncQueueKey('user-1'), '{broken');
    expect(readQueuedTheme('user-1')).toBeNull();

    const putRemote = vi.fn().mockResolvedValue({ theme: 'nord', updatedAt: 'now' });
    const controller = createThemeSyncController({
      userId: 'user-1',
      getLocalTheme: () => 'crew',
      applyLocalTheme: vi.fn(),
      getRemoteTheme: vi.fn(),
      putRemoteTheme: putRemote,
    });

    controller.dispose();
    controller.notifyLocalTheme('nord');
    await controller.reconcile();
    await flush();

    expect(putRemote).not.toHaveBeenCalled();
    expect(readQueuedTheme('user-1')).toBeNull();
    clearQueuedTheme('user-1');
  });
});
