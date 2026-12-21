import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  alephAuthSignIn,
  alephAuthSignOut,
  alephAuthStatus,
  parseAlephAuthUser,
} from '../alephAuthApi';
import { getTransport, setTransport, type MockTransport } from '../../lib/transport';

const internalsKey = '__TAURI_INTERNALS__';
let originalInternals: PropertyDescriptor | undefined;

function installNativeInvoke(invoke: ReturnType<typeof vi.fn>) {
  Object.defineProperty(window, internalsKey, {
    configurable: true,
    writable: true,
    value: { invoke },
  });
}

beforeEach(() => {
  originalInternals = Object.getOwnPropertyDescriptor(window, internalsKey);
  setTransport(null);
});

afterEach(() => {
  setTransport(null);
  if (originalInternals) {
    Object.defineProperty(window, internalsKey, originalInternals);
  } else {
    delete (window as unknown as Record<string, unknown>)[internalsKey];
  }
});

describe('native Aleph auth API', () => {
  it('calls the three allowlisted native commands with exact arguments', async () => {
    const invoke = vi.fn(async (cmd: string) => {
      if (cmd === 'aleph_auth_status') return { userId: 'user-1', email: 'ada@example.com' };
      if (cmd === 'aleph_auth_sign_in') return { userId: 'user-1', email: 'ada@example.com' };
      if (cmd === 'aleph_auth_sign_out') return { userId: null, email: null };
      return null;
    });
    installNativeInvoke(invoke);

    await expect(alephAuthStatus()).resolves.toEqual({
      userId: 'user-1',
      email: 'ada@example.com',
    });
    await expect(alephAuthSignIn(' ada@example.com ', 'pw-not-logged')).resolves.toEqual({
      userId: 'user-1',
      email: 'ada@example.com',
    });
    await expect(alephAuthSignOut()).resolves.toBeUndefined();

    expect(invoke.mock.calls).toEqual([
      ['aleph_auth_status', {}],
      ['aleph_auth_sign_in', { email: 'ada@example.com', password: 'pw-not-logged' }],
      ['aleph_auth_sign_out', {}],
    ]);
  });

  it('never forwards auth commands through the swappable transport seam', async () => {
    const invoke = vi.fn().mockResolvedValue({ userId: 'u1', email: 'u1@example.com' });
    installNativeInvoke(invoke);
    setTransport('mock');
    const transport = getTransport() as MockTransport;

    await alephAuthSignIn('u1@example.com', 'secret');
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(transport.calls).toEqual([]);
  });

  it('treats a null or empty userId as unauthenticated', async () => {
    const invoke = vi
      .fn()
      .mockResolvedValueOnce({ userId: null, email: null })
      .mockResolvedValueOnce({ userId: '   ', email: 'a@b.c' });
    installNativeInvoke(invoke);

    await expect(alephAuthStatus()).resolves.toBeNull();
    await expect(alephAuthStatus()).resolves.toBeNull();
  });

  it('rejects malformed or missing-userId payloads instead of authenticating', async () => {
    const invoke = vi
      .fn()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ email: 'a@b.c' })
      .mockResolvedValueOnce({ userId: 42, email: 'a@b.c' })
      .mockResolvedValueOnce({ userId: 'u1', email: 99 });
    installNativeInvoke(invoke);

    await expect(alephAuthStatus()).rejects.toThrow(/invalid account response/i);
    await expect(alephAuthStatus()).rejects.toThrow(/invalid account response/i);
    await expect(alephAuthStatus()).rejects.toThrow(/invalid account response/i);
    await expect(alephAuthStatus()).rejects.toThrow(/invalid account response/i);
    expect(() => parseAlephAuthUser([])).toThrow(/invalid account response/i);
  });

  it('fails closed when the native runtime is unavailable', async () => {
    delete (window as unknown as Record<string, unknown>)[internalsKey];
    await expect(alephAuthStatus()).rejects.toThrow(/unavailable/i);
    await expect(alephAuthSignIn('a@b.c', 'secret')).rejects.toThrow(/unavailable/i);
  });

  it('never logs the password or session', async () => {
    const logs = [
      vi.spyOn(console, 'log').mockImplementation(() => {}),
      vi.spyOn(console, 'warn').mockImplementation(() => {}),
      vi.spyOn(console, 'error').mockImplementation(() => {}),
    ];
    const invoke = vi.fn().mockRejectedValue(new Error('Incorrect email or password.'));
    installNativeInvoke(invoke);

    await expect(alephAuthSignIn('a@b.c', 'super-secret-password')).rejects.toThrow(
      'Incorrect email or password.',
    );
    const serialized = JSON.stringify(logs.flatMap((spy) => spy.mock.calls));
    expect(serialized).not.toContain('super-secret-password');
    logs.forEach((spy) => spy.mockRestore());
  });
});
