import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessThreadDelete: vi.fn(),
}));

vi.mock('../../../lib/api/bots', () => ({
  botList: vi.fn().mockResolvedValue([]),
  botCreate: vi.fn(),
  botUpdate: vi.fn(),
  botDelete: vi.fn(),
  botRun: vi.fn(),
  botTasks: vi.fn().mockResolvedValue([]),
  botCancelTask: vi.fn().mockResolvedValue(true),
  botRetryTask: vi.fn(),
}));

import Rail from '../Rail';
import { ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT } from '../../../auth/authEvents';
import { setAlephUser } from '../../../auth/authUser';
import { takePendingSettingsTab } from '../../../packages/settings/settingsNav';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';

beforeEach(() => {
  localStorage.removeItem('haru:profile');
  setAlephUser(null);
  takePendingSettingsTab('general');
  useAgentPrefs.setState({ lastProjectPath: null });
  useAgentWindowStore.setState({
    view: 'dashboard',
    openConversationId: null,
    openRoomId: null,
    settingsOpen: false,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'dashboard', conversationId: null }],
    navIndex: 0,
    sessions: [],
    pending: [],
    closedThreadIds: [],
  });
  useHaruStore.setState({
    projects: [],
    currentProject: null,
    selectedProject: null,
  });
  useStore.setState({
    profile: {
      ...useStore.getState().profile,
      displayName: '',
      email: undefined,
    },
  });
});

afterEach(() => {
  cleanup();
  localStorage.removeItem('haru:profile');
});

describe('rail profile footer', () => {
  it('shows the local profile and opens the drop-up from the footer (no separate settings gear)', () => {
    localStorage.setItem(
      'haru:profile',
      JSON.stringify({ name: 'Ada Lovelace', email: 'ada@example.com' }),
    );
    render(<Rail groups={[]} flat={[]} loading={false} />);

    expect(screen.getByText('Ada Lovelace')).toBeInTheDocument();
    expect(screen.getByText('ada@example.com')).toBeInTheDocument();
    expect(screen.getByText('AL')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'EVO status' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Settings' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Account menu for Ada Lovelace' }));
    expect(screen.getByRole('menu', { name: 'Account menu' })).toBeInTheDocument();
  });

  it('shows the signed-in Aleph user id and email in the footer and drop-up', () => {
    setAlephUser({ userId: 'user-1234-abcd-5678', email: 'ada@aleph.xyz' });
    render(<Rail groups={[]} flat={[]} loading={false} />);

    expect(screen.getByText('ada')).toBeInTheDocument();
    expect(screen.getByText('ada@aleph.xyz')).toBeInTheDocument();
    expect(screen.getByText('ID user-123…5678')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Account menu for ada' }));
    const menu = screen.getByRole('menu', { name: 'Account menu' });
    expect(menu.textContent).toContain('user-1234-abcd-5678');
    expect(menu.textContent).toContain('ada@aleph.xyz');
  });

  it('falls back to Aleph User and the active workspace', () => {
    useHaruStore.setState({
      selectedProject: {
        id: 'p1',
        name: 'Alpha',
        path: 'C:/work/alpha',
        added_at: 1,
        last_opened_at: 1,
      },
    });
    render(<Rail groups={[]} flat={[]} loading={false} />);

    expect(screen.getByText('Aleph User')).toBeInTheDocument();
    expect(screen.getByText('Alpha')).toBeInTheDocument();
    expect(screen.getByText('AU')).toBeInTheDocument();
  });

  it('uses the store profile when no local profile blob exists', () => {
    useStore.setState({
      profile: {
        ...useStore.getState().profile,
        displayName: 'Grace Hopper',
        email: 'grace@example.com',
      },
    });
    render(<Rail groups={[]} flat={[]} loading={false} />);

    expect(screen.getByText('Grace Hopper')).toBeInTheDocument();
    expect(screen.getByText('grace@example.com')).toBeInTheDocument();
    expect(screen.getByText('GH')).toBeInTheDocument();
  });

  it('opens the account menu from the profile chip with settings and sign out', () => {
    localStorage.setItem(
      'haru:profile',
      JSON.stringify({ name: 'Ada Lovelace', email: 'ada@example.com' }),
    );
    render(<Rail groups={[]} flat={[]} loading={false} />);

    fireEvent.click(screen.getByRole('button', { name: 'Account menu for Ada Lovelace' }));
    expect(screen.getByRole('menu', { name: 'Account menu' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Settings' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Appearance' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Keyboard shortcuts' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Providers' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Sign out' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('menuitem', { name: 'Appearance' }));
    expect(useAgentWindowStore.getState().settingsOpen).toBe(true);
    expect(takePendingSettingsTab('general')).toBe('appearance');
  });

  it('requests sign-out from the account menu', () => {
    localStorage.setItem(
      'haru:profile',
      JSON.stringify({ name: 'Ada Lovelace', email: 'ada@example.com' }),
    );
    const onRequest = vi.fn();
    window.addEventListener(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT, onRequest);
    render(<Rail groups={[]} flat={[]} loading={false} />);

    fireEvent.click(screen.getByRole('button', { name: 'Account menu for Ada Lovelace' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Sign out' }));
    expect(onRequest).toHaveBeenCalledTimes(1);
    window.removeEventListener(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT, onRequest);
  });
});
