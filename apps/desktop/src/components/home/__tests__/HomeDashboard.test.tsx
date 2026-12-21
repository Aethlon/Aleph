import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ComponentProps } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { FolderPlusIcon, GearIcon } from '@phosphor-icons/react';
import HomeDashboard from '../HomeDashboard';

const PROJECTS = [
  { id: 'p1', name: 'Haru', path: 'C:/work/haru' },
  { id: 'p2', name: 'Site', path: 'C:/work/site' },
];

const SESSIONS = [
  {
    id: 't1',
    title: 'Fix the parser',
    projectPath: 'C:/work/haru',
    projectName: 'Haru',
    startedAtMs: Date.now(),
  },
  {
    id: 't2',
    title: 'Polish the landing page',
    projectPath: 'C:/work/site',
    projectName: 'Site',
    startedAtMs: Date.now() - 1000,
  },
];

function renderDashboard(overrides: Partial<ComponentProps<typeof HomeDashboard>> = {}) {
  const props: ComponentProps<typeof HomeDashboard> = {
    projects: PROJECTS,
    selectedProjectPath: null,
    onSelectProject: vi.fn(),
    onAddProject: vi.fn(),
    searchPlaceholder: 'Search sessions',
    sessions: SESSIONS,
    sessionTitle: 'All sessions',
    sessionsEmpty: { title: 'No sessions yet', hint: 'Start one.' },
    onOpenSession: vi.fn(),
    ...overrides,
  };
  render(<HomeDashboard {...props} />);
  return props;
}

const ORIGINAL_WIDTH = window.innerWidth;

function setViewport(width: number): void {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
  fireEvent(window, new Event('resize'));
}

afterEach(() => {
  cleanup();
  setViewport(ORIGINAL_WIDTH);
});

const MANY_SESSIONS = [1, 2, 3, 4].map((n) => ({
  id: `haru-${n}`,
  title: `Haru session ${n}`,
  projectPath: 'C:/work/haru',
  projectName: 'Haru',
  startedAtMs: Date.now() - n * 1000,
}));

describe('HomeDashboard', () => {
  it('renders the shared project and session frame', () => {
    renderDashboard();

    expect(screen.getByRole('searchbox', { name: 'Search projects and sessions' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /All projects/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Haru' })).toBeInTheDocument();
    expect(screen.getByText('Fix the parser')).toBeInTheDocument();
    expect(screen.getByText('Polish the landing page')).toBeInTheDocument();
  });

  it('filters sessions and selects a project through the shared controls', async () => {
    const user = userEvent.setup();
    const props = renderDashboard({ allowAllProjects: false });

    await user.type(screen.getByRole('searchbox', { name: 'Search projects and sessions' }), 'parser');
    expect(screen.getByText('Fix the parser')).toBeInTheDocument();
    expect(screen.queryByText('Polish the landing page')).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Site' }));
    expect(props.onSelectProject).toHaveBeenCalledWith('C:/work/site');
  });

  it('exposes the per-surface primary action and footer actions', async () => {
    const user = userEvent.setup();
    const primary = vi.fn();
    const settings = vi.fn();
    renderDashboard({
      primaryAction: { id: 'open', label: 'Open folder', icon: FolderPlusIcon, onClick: primary },
      actions: [{ id: 'settings', label: 'Settings', icon: GearIcon, onClick: settings }],
    });

    await user.click(screen.getByRole('button', { name: 'Open folder' }));
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    expect(primary).toHaveBeenCalledTimes(1);
    expect(settings).toHaveBeenCalledTimes(1);
  });
});

describe('HomeDashboard narrow project list', () => {
  it('replaces the grid and All-projects chrome with plain project rows', () => {
    setViewport(390);
    renderDashboard();

    expect(document.querySelector('.haru-home-grid')).toBeNull();
    expect(document.querySelector('.haru-home-list')).not.toBeNull();
    expect(screen.queryByRole('button', { name: /All projects/ })).toBeNull();
    expect(screen.getByRole('button', { name: 'Haru' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Site' })).toBeInTheDocument();
  });

  it('expands a project to its three most recent sessions, recent first', async () => {
    setViewport(390);
    renderDashboard({ sessions: MANY_SESSIONS, selectedProjectPath: 'C:/work/haru' });
    const user = userEvent.setup();

    const row = screen.getByRole('button', { name: 'Haru' });
    expect(row).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('Haru session 1')).toBeInTheDocument();
    expect(screen.getByText('Haru session 2')).toBeInTheDocument();
    expect(screen.getByText('Haru session 3')).toBeInTheDocument();
    expect(screen.queryByText('Haru session 4')).toBeNull();
    const first = screen.getByText('Haru session 1');
    const third = screen.getByText('Haru session 3');
    expect(
      first.compareDocumentPosition(third) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    // Collapsing the row hides its sessions again.
    await user.click(row);
    expect(row).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Haru session 1')).toBeNull();
  });

  it('shows a quiet Show all only past three sessions and expands inline by default', async () => {
    setViewport(390);
    renderDashboard({ sessions: MANY_SESSIONS, selectedProjectPath: 'C:/work/haru' });
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Show all' }));
    expect(screen.getByText('Haru session 4')).toBeInTheDocument();
  });

  it('routes Show all to the full session list when the surface provides one', async () => {
    setViewport(390);
    const onShowAllSessions = vi.fn();
    renderDashboard({
      sessions: MANY_SESSIONS,
      selectedProjectPath: 'C:/work/haru',
      onShowAllSessions,
    });
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Show all' }));
    expect(onShowAllSessions).toHaveBeenCalledWith('C:/work/haru');
    expect(screen.queryByText('Haru session 4')).toBeNull();
  });
});

