import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, waitFor } from '@testing-library/react';

const {
  alephThemeGetMock,
  alephThemeSetMock,
  alephAuthUserIdMock,
} = vi.hoisted(() => ({
  alephThemeGetMock: vi.fn(),
  alephThemeSetMock: vi.fn(),
  alephAuthUserIdMock: vi.fn(),
}));

vi.mock('../../lib/api/alephTheme', () => ({
  alephThemeGet: alephThemeGetMock,
  alephThemeSet: alephThemeSetMock,
  alephAuthUserId: alephAuthUserIdMock,
}));

import ThemeSyncMount from '../ThemeSyncMount';
import { useStore } from '../../store';
import { readQueuedTheme } from '../../lib/theme/themeSync';

beforeEach(() => {
  localStorage.clear();
  document.documentElement.className = '';
  document.documentElement.removeAttribute('style');
  document.documentElement.removeAttribute('data-theme-mode');
  useStore.setState({
    themeMode: 'dark',
    theme: 'crew',
    darkThemeId: 'crew',
    lightThemeId: 'opencode-light',
    customDarkTheme: null,
    customLightTheme: null,
  });
  alephThemeGetMock.mockReset().mockResolvedValue({ theme: null, updatedAt: null });
  alephThemeSetMock.mockReset().mockResolvedValue({ theme: 'crew', updatedAt: 'now' });
  alephAuthUserIdMock.mockReset().mockResolvedValue('user-1');
});

afterEach(() => cleanup());

describe('ThemeSyncMount', () => {
  it('reconciles on mount (login), applies remote theme, and re-reads on focus', async () => {
    alephThemeGetMock
      .mockResolvedValueOnce({ theme: 'sand', updatedAt: '2026-12-19T12:00:00Z' })
      .mockResolvedValueOnce({ theme: 'sand', updatedAt: '2026-12-19T12:00:00Z' });

    render(<ThemeSyncMount userId="user-1" />);

    await waitFor(() => expect(useStore.getState().theme).toBe('sand'));
    expect(alephThemeGetMock).toHaveBeenCalledTimes(1);
    expect(alephThemeSetMock).not.toHaveBeenCalled();
    expect(readQueuedTheme('user-1')).toBeNull();

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });

    await waitFor(() => expect(alephThemeGetMock).toHaveBeenCalledTimes(2));
    expect(alephThemeSetMock).not.toHaveBeenCalled();
    expect(useStore.getState().theme).toBe('sand');
  });

  it('pushes only the final local theme and never echoes a remote adoption', async () => {
    alephThemeGetMock.mockResolvedValue({ theme: 'crew', updatedAt: 'now' });

    render(<ThemeSyncMount userId="user-1" />);
    await waitFor(() => expect(alephThemeGetMock).toHaveBeenCalledTimes(1));

    act(() => {
      useStore.getState().setTheme('sand');
    });

    await waitFor(() => expect(alephThemeSetMock).toHaveBeenCalledWith('sand'));
    expect(alephThemeSetMock).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(readQueuedTheme('user-1')).toBeNull());
    expect(alephThemeGetMock).toHaveBeenCalledTimes(1);
  });

  it('resolves the user id from aleph_auth_status when no prop is passed', async () => {
    alephAuthUserIdMock.mockResolvedValue('user-42');
    alephThemeGetMock.mockResolvedValue({ theme: 'nord', updatedAt: 'now' });

    render(<ThemeSyncMount />);

    await waitFor(() => expect(useStore.getState().theme).toBe('nord'));
    expect(alephAuthUserIdMock).toHaveBeenCalledTimes(1);
    expect(alephThemeGetMock).toHaveBeenCalledTimes(1);
  });
});
