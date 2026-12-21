import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import AlephAuthGate from '../AlephAuthGate';
import { ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT, ALEPH_AUTH_SIGNED_OUT_EVENT } from '../authEvents';

const api = vi.hoisted(() => ({
  status: vi.fn(),
  signIn: vi.fn(),
  signOut: vi.fn(),
}));
const clearMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));

vi.mock('../alephAuthApi', () => ({
  alephAuthStatus: api.status,
  alephAuthSignIn: api.signIn,
  alephAuthSignOut: api.signOut,
}));

vi.mock('../clearWorkspaceState', () => ({
  clearSensitiveWorkspaceState: clearMock,
}));

const USER = { userId: 'user-1', email: 'ada@example.com' };

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function renderGate(extra?: { onAuthenticated?: () => void | (() => void) }) {
  const workspace = vi.fn(() => <div data-testid="workspace">workspace data</div>);
  const Workspace = workspace;
  const utils = render(
    <AlephAuthGate surface="agent" onAuthenticated={extra?.onAuthenticated}>
      <Workspace />
    </AlephAuthGate>,
  );
  return { ...utils, workspace };
}

let signOutListener: ((event: { payload: unknown }) => void) | null = null;

beforeEach(() => {
  api.status.mockReset();
  api.signIn.mockReset();
  api.signOut.mockReset().mockResolvedValue(undefined);
  clearMock.mockClear();
  signOutListener = null;
  vi.mocked(listen).mockImplementation(async (event: string, cb: unknown) => {
    if (event === ALEPH_AUTH_SIGNED_OUT_EVENT) {
      signOutListener = cb as (event: { payload: unknown }) => void;
    }
    return () => {};
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
});

describe('AlephAuthGate', () => {
  it('mounts no workspace while checking, then mounts it only after a valid user', async () => {
    const pending = deferred<typeof USER | null>();
    api.status.mockReturnValue(pending.promise);
    const { workspace } = renderGate();

    expect(screen.getByText(/checking your aleph account/i)).toBeInTheDocument();
    expect(screen.queryByTestId('workspace')).toBeNull();
    expect(workspace).not.toHaveBeenCalled();

    await act(async () => pending.resolve(USER));
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    expect(workspace).toHaveBeenCalledTimes(1);
  });

  it('fails closed to sign-in when unauthenticated, with no guest skip', async () => {
    api.status.mockResolvedValue(null);
    const { workspace } = renderGate();

    expect(await screen.findByRole('heading', { name: 'Sign in to Aleph' })).toBeInTheDocument();
    expect(screen.queryByTestId('workspace')).toBeNull();
    expect(workspace).not.toHaveBeenCalled();
    expect(clearMock).toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: /skip|guest|continue without/i })).toBeNull();
  });

  it('fails closed on a status rejection and retries without mounting the workspace', async () => {
    api.status.mockRejectedValueOnce(new Error('offline'));
    api.status.mockResolvedValueOnce(USER);
    const { workspace } = renderGate();

    expect(await screen.findByRole('heading', { name: /could not verify/i })).toBeInTheDocument();
    expect(screen.getByText('offline')).toBeInTheDocument();
    expect(screen.queryByTestId('workspace')).toBeNull();
    expect(workspace).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    expect(api.status).toHaveBeenCalledTimes(2);
    expect(workspace).toHaveBeenCalledTimes(1);
  });

  it('signs in with email/password, clears the password immediately, and mounts only after success', async () => {
    api.status.mockResolvedValue(null);
    const pending = deferred<typeof USER>();
    api.signIn.mockReturnValue(pending.promise);
    const { workspace } = renderGate();

    await screen.findByRole('heading', { name: 'Sign in to Aleph' });
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: ' ada@example.com ' } });
    const password = screen.getByLabelText('Password') as HTMLInputElement;
    fireEvent.change(password, { target: { value: 'pw-123' } });
    expect(password.value).toBe('pw-123');

    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));

    // Cleared from the DOM/state before the backend answers.
    expect(password.value).toBe('');
    expect(api.signIn).toHaveBeenCalledWith('ada@example.com', 'pw-123');
    expect(screen.queryByTestId('workspace')).toBeNull();
    expect(workspace).not.toHaveBeenCalled();

    await act(async () => pending.resolve(USER));
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    expect(clearMock).toHaveBeenCalled();
  });

  it('keeps the sign-in form retryable on a rejected sign-in and never logs the password', async () => {
    api.status.mockResolvedValue(null);
    const logs = [
      vi.spyOn(console, 'log').mockImplementation(() => {}),
      vi.spyOn(console, 'warn').mockImplementation(() => {}),
      vi.spyOn(console, 'error').mockImplementation(() => {}),
    ];
    api.signIn
      .mockRejectedValueOnce(new Error('Incorrect email or password.'))
      .mockResolvedValueOnce(USER);
    renderGate();

    await screen.findByRole('heading', { name: 'Sign in to Aleph' });
    fireEvent.change(screen.getByLabelText('Email'), { target: { value: 'ada@example.com' } });
    const password = screen.getByLabelText('Password') as HTMLInputElement;
    fireEvent.change(password, { target: { value: 'super-secret-pw' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('Incorrect email or password.');
    expect(password.value).toBe('');
    expect((screen.getByLabelText('Email') as HTMLInputElement).value).toBe('ada@example.com');
    expect(screen.queryByTestId('workspace')).toBeNull();

    fireEvent.change(password, { target: { value: 'super-secret-pw-2' } });
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    const serialized = JSON.stringify(logs.flatMap((spy) => spy.mock.calls));
    expect(serialized).not.toContain('super-secret-pw');
    logs.forEach((spy) => spy.mockRestore());
  });

  it('has no sign-out button in the navbar and still unmounts on an in-window sign-out request', async () => {
    api.status.mockResolvedValue(USER);
    api.signOut.mockRejectedValueOnce(new Error('native sign-out failed'));
    const cleanupBoot = vi.fn();
    const { workspace } = renderGate({ onAuthenticated: () => cleanupBoot });

    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Sign out' })).toBeNull();
    act(() => {
      window.dispatchEvent(new Event(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT));
    });

    await waitFor(() => expect(screen.queryByTestId('workspace')).toBeNull());
    expect(api.signOut).toHaveBeenCalledTimes(1);
    expect(clearMock).toHaveBeenCalled();
    expect(cleanupBoot).toHaveBeenCalledTimes(1);
    expect(await screen.findByRole('heading', { name: 'Sign in to Aleph' })).toBeInTheDocument();
    expect(await screen.findByRole('alert')).toHaveTextContent(/did not confirm sign-out/i);
    expect(workspace).toHaveBeenCalledTimes(1);
  });

  it('revalidates on focus and unmounts on expiry', async () => {
    api.status.mockResolvedValueOnce(USER).mockResolvedValueOnce(null);
    const cleanupBoot = vi.fn();
    renderGate({ onAuthenticated: () => cleanupBoot });

    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    await act(async () => {
      await Promise.resolve();
    });
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });

    await waitFor(() => expect(screen.queryByTestId('workspace')).toBeNull());
    expect(await screen.findByRole('heading', { name: 'Sign in to Aleph' })).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent(/session expired/i);
    expect(clearMock).toHaveBeenCalled();
    expect(cleanupBoot).toHaveBeenCalledTimes(1);
  });

  it('revalidates every minute and fails closed offline', async () => {
    const intervalSpy = vi.spyOn(window, 'setInterval');
    api.status
      .mockResolvedValueOnce(USER)
      .mockRejectedValueOnce(new Error('network down'));
    const cleanupBoot = vi.fn();
    renderGate({ onAuthenticated: () => cleanupBoot });

    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    const call = intervalSpy.mock.calls.find(([, ms]) => ms === 60_000);
    expect(call).toBeDefined();
    const tick = call?.[0] as () => void;
    act(() => {
      tick();
    });

    await waitFor(() => expect(screen.queryByTestId('workspace')).toBeNull());
    expect(await screen.findByRole('heading', { name: /could not verify/i })).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('network down');
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
    expect(clearMock).toHaveBeenCalled();
    expect(cleanupBoot).toHaveBeenCalledTimes(1);
  });

  it('fails closed when the signed-in account changes on revalidation', async () => {
    api.status
      .mockResolvedValueOnce(USER)
      .mockResolvedValueOnce({ userId: 'user-2', email: 'other@example.com' });
    renderGate();
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();
    await act(async () => {
      await Promise.resolve();
    });

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    await waitFor(() => expect(screen.queryByTestId('workspace')).toBeNull());
    expect(await screen.findByRole('heading', { name: 'Sign in to Aleph' })).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent(/account changed/i);
  });

  it('unmounts immediately on a cross-window sign-out ping', async () => {
    api.status.mockResolvedValue(USER);
    const cleanupBoot = vi.fn();
    renderGate({ onAuthenticated: () => cleanupBoot });
    expect(await screen.findByTestId('workspace')).toBeInTheDocument();

    await waitFor(() => expect(signOutListener).not.toBeNull());
    act(() => {
      signOutListener?.({ payload: { source: 'another-window', ts: Date.now() } });
    });

    await waitFor(() => expect(screen.queryByTestId('workspace')).toBeNull());
    expect(await screen.findByRole('heading', { name: 'Sign in to Aleph' })).toBeInTheDocument();
    expect((await screen.findAllByText('You signed out.')).length).toBeGreaterThan(0);
    expect(clearMock).toHaveBeenCalled();
    expect(cleanupBoot).toHaveBeenCalledTimes(1);
  });
});
