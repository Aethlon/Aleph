import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  alephAuthUserId,
  alephThemeGet,
  alephThemeSet,
  normalizeAlephThemePreference,
  normalizeAlephThemeUpdate,
} from '../alephTheme';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

function setNativeInternals(invoke: typeof invokeMock | undefined) {
  const target = window as unknown as { __TAURI_INTERNALS__?: { invoke?: typeof invokeMock } };
  if (invoke) target.__TAURI_INTERNALS__ = { invoke };
  else delete target.__TAURI_INTERNALS__;
}

beforeEach(() => {
  invokeMock.mockReset().mockResolvedValue(null);
  setNativeInternals(invokeMock);
});

afterEach(() => {
  setNativeInternals(undefined);
});

describe('aleph theme api', () => {
  it('calls the native theme bridge commands with the expected arguments', async () => {
    invokeMock.mockResolvedValueOnce({
      theme: 'nord',
      updatedAt: '2026-12-19T12:00:00.000Z',
    });
    await expect(alephThemeGet()).resolves.toEqual({
      theme: 'nord',
      updatedAt: '2026-12-19T12:00:00.000Z',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('aleph_theme_get', {});

    invokeMock.mockResolvedValueOnce({
      theme: 'sand',
      updatedAt: '2026-12-19T12:00:01.000Z',
    });
    await expect(alephThemeSet('sand')).resolves.toEqual({
      theme: 'sand',
      updatedAt: '2026-12-19T12:00:01.000Z',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('aleph_theme_set', { theme: 'sand' });
  });

  it('fails closed when the native bridge is missing', async () => {
    setNativeInternals(undefined);
    await expect(alephThemeGet()).rejects.toThrow(/native Aleph theme bridge is unavailable/i);
  });

  it('normalizes empty and snake_case payloads tolerantly', async () => {
    expect(normalizeAlephThemePreference({ theme: null, updated_at: null })).toEqual({
      theme: null,
      updatedAt: null,
    });
    expect(normalizeAlephThemePreference({ theme: '  ', updated_at: 'now' })).toEqual({
      theme: null,
      updatedAt: 'now',
    });
    expect(normalizeAlephThemeUpdate({ theme: 'crew', updated_at: 'now' })).toEqual({
      theme: 'crew',
      updatedAt: 'now',
    });
    expect(() => normalizeAlephThemeUpdate({ theme: null })).toThrow(/did not return/i);
  });

  it('reads the authenticated user id from aleph_auth_status', async () => {
    invokeMock.mockResolvedValueOnce({ userId: 'user-1', email: 'a@example.com' });
    await expect(alephAuthUserId()).resolves.toBe('user-1');
    expect(invokeMock).toHaveBeenLastCalledWith('aleph_auth_status', {});

    invokeMock.mockResolvedValueOnce({ user_id: 'user-2' });
    await expect(alephAuthUserId()).resolves.toBe('user-2');

    invokeMock.mockResolvedValueOnce({ userId: null });
    await expect(alephAuthUserId()).resolves.toBeNull();
  });
});
