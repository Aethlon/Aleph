/**
 * The ADE at phone widths: there is no chrome menubar at all — a single
 * floating icon toggles the full-screen rail page over the canvas. On desktop
 * the rail is always visible; the chrome carries only the drag region and the
 * native window buttons, and the rail nav is Dashboard / Source Control /
 * Artifacts with Crew and Sessions (project sessions, chat threads, rooms)
 * below.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

vi.mock('../canvas/Canvas', () => ({
  default: () => <div data-testid="canvas" />,
}));

const conversations = vi.hoisted(() => ({ current: [] as unknown[] }));

vi.mock('../conversations/useConversations', () => ({
  useConversations: () => ({ groups: [], flat: conversations.current, loading: false }),
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../useCompletionAlerts', () => ({ useCompletionAlerts: () => {} }));

vi.mock('../onboarding/FirstRunProviderSetup', () => ({ default: () => null }));

vi.mock('../onboarding/useFirstRunProviderGate', () => ({
  useFirstRunProviderGate: () => ({
    phase: 'hidden',
    providers: [],
    loading: false,
    loadFailed: false,
    refresh: vi.fn(),
    skip: vi.fn(),
    complete: vi.fn(),
    openProviderSettings: vi.fn(),
  }),
}));

vi.mock('../../lib/windowAgent', () => ({
  COMPOSER_SEED_EVENT: 'haru:composer-seed',
  XW_EVENTS: {
    newConversation: 'haru-xw:new-conversation',
    modelChanged: 'haru-xw:model-changed',
    openInChat: 'haru-xw:open-in-chat',
    agentReadyRequest: 'haru-xw:agent-ready-request',
  },
  listenXw: vi.fn().mockResolvedValue(() => {}),
  markAgentWindowReady: vi.fn(),
  replyAgentWindowReady: vi.fn(),
  takePendingOpenBotThread: vi.fn().mockReturnValue(null),
}));

vi.mock('../../components/composer/useSlashActions', () => ({
  registerComposerAction: vi.fn(),
}));

vi.mock('../../lib/api/mcp', () => ({ listMcpTools: vi.fn().mockResolvedValue([]) }));

vi.mock('../../lib/api/harness', () => ({
  harnessAbort: vi.fn().mockResolvedValue(undefined),
  harnessThreadDelete: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../lib/surface', () => ({ getActiveSurface: () => 'agent' }));

vi.mock('../history/HistoryWindow', () => ({ HistoryWindowHost: () => null }));

vi.mock('../../packages/agent-ui/approval/ToolApproval', () => ({
  ToolApprovalQueue: () => null,
}));

import AgentWorkspace from '../AgentWorkspace';
import Chrome from '../chrome/Chrome';
import { setRailPageOpen } from '../layout';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import type { ConversationItem } from '../conversations/useConversations';

const DESKTOP_WIDTH = 1200;
const originalInnerWidth = window.innerWidth;

function setViewport(width: number): void {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
  fireEvent(window, new Event('resize'));
}

function item(threadId: string, title: string): ConversationItem {
  return {
    sessionId: `s-${threadId}`,
    threadId,
    sessionIds: [`s-${threadId}`],
    dir: '/p',
    mode: 'agent',
    title,
    status: 'completed',
    startedAtMs: 1,
    running: false,
  };
}

function renderWorkspace() {
  return render(
    <>
      <Chrome />
      <AgentWorkspace />
    </>,
  );
}

beforeEach(() => {
  conversations.current = [];
  setRailPageOpen(false);
  useAgentPrefs.setState({ railCollapsed: false });
  useAgentWindowStore.setState({
    view: 'dashboard',
    openConversationId: null,
    openRoomId: null,
    settingsOpen: false,
    composeOpen: false,
    historyOpen: false,
    dockOpen: false,
  });
});

afterEach(() => {
  cleanup();
  setRailPageOpen(false);
  setViewport(originalInnerWidth);
});

describe('ADE narrow rail page', () => {
  it('renders the desktop rail with the new primary nav', async () => {
    setViewport(DESKTOP_WIDTH);
    const { container } = renderWorkspace();
    const user = userEvent.setup();

    const workspace = container.querySelector('.haw-workspace');
    expect(workspace).not.toHaveClass('is-narrow');
    expect(workspace).not.toHaveClass('is-rail-page-open');

    // Desktop keeps the menubar drag region + window controls, but no Home
    // icon or sidebar toggle in the chrome.
    const menubar = container.querySelector('.haru-agent-menubar');
    expect(menubar).not.toBeNull();
    expect(within(menubar as HTMLElement).queryByRole('button', { name: 'Home' })).toBeNull();
    // The sidebar toggle lives in the top bar and shows/hides the rail.
    expect(screen.getByRole('button', { name: 'Hide sidebar' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Minimize' })).toBeInTheDocument();

    const nav = screen.getByRole('navigation', { name: 'Workspace views' });
    expect(
      Array.from(nav.querySelectorAll('.haw-rail-navitem')).map((entry) => entry.textContent?.trim()),
    ).toEqual([
      'Home',
      'New session',
      'Search sessions',
      'Crew',
      'Inbox',
      'Source Control',
      'Cloud',
      'Artifacts',
    ]);
    expect(screen.queryByRole('button', { name: /^Vanta Graph/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Rooms/ })).toBeNull();

    // Explicit New session row, not just an icon.
    const newButton = nav.querySelector('.haw-rail-navitem--new');
    expect(newButton).not.toBeNull();
    expect(newButton?.textContent).toContain('New session');
    expect(container.querySelector('.haw-rail-floating-actions')).toBeNull();
    expect(container.querySelector('.haw-rail-float-new')).toBeNull();
    expect(container.querySelector('.haw-rail-float-settings')).toBeNull();

    const shell = container.querySelector('.haw-rail-shell');
    expect(shell).not.toHaveClass('is-collapsed');
    expect(shell).not.toHaveAttribute('aria-hidden');

    // Home (Dashboard) is the default view.
    expect(screen.getByRole('button', { name: 'Home' })).toHaveAttribute('aria-current', 'page');
    expect(screen.getByRole('button', { name: 'Home' })).toHaveClass('haw-active');

    // Clicking the explicit New session row opens the home composer.
    await user.click(newButton as HTMLElement);
    expect(useAgentWindowStore.getState()).toMatchObject({ view: 'home', composeOpen: true });
  });

  it('shows the rail again from the top-bar sidebar toggle', async () => {
    setViewport(DESKTOP_WIDTH);
    const { container } = renderWorkspace();
    const shell = container.querySelector('.haw-rail-shell');
    expect(shell).not.toHaveClass('is-collapsed');
    fireEvent.click(screen.getByRole('button', { name: 'Hide sidebar' }));
    await waitFor(() => expect(shell).toHaveClass('is-collapsed'));
    fireEvent.click(screen.getByRole('button', { name: 'Show sidebar' }));
    await waitFor(() => expect(shell).not.toHaveClass('is-collapsed'));
  });

  it('has no menubar on narrow, and the floating toggle opens and closes the rail page', async () => {
    setViewport(390);
    const { container } = renderWorkspace();
    const user = userEvent.setup();

    expect(container.querySelector('.haru-agent-menubar')).toBeNull();
    expect(container.querySelector('.haru-agent-chrome')).toBeNull();
    const strip = container.querySelector('.haru-agent-narrow-drag-strip');
    expect(strip).not.toBeNull();
    expect(strip).toHaveAttribute('data-tauri-drag-region');

    const workspace = container.querySelector('.haw-workspace');
    const shell = container.querySelector('.haw-rail-shell');
    expect(workspace).toHaveClass('is-narrow');
    expect(workspace).not.toHaveClass('is-rail-page-open');
    expect(shell).toHaveClass('is-collapsed');
    expect(shell).toHaveAttribute('aria-hidden', 'true');

    const toggle = screen.getByRole('button', { name: 'Open sidebar' });
    expect(toggle).toHaveClass('haru-agent-floating-rail-toggle');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);

    expect(workspace).toHaveClass('is-rail-page-open');
    expect(shell).not.toHaveClass('is-collapsed');
    expect(shell).not.toHaveAttribute('aria-hidden');
    expect(container.querySelector('.haw-rail')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Close sidebar' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );

    const nav = screen.getByRole('navigation', { name: 'Workspace views' });
    expect(within(nav).getByRole('button', { name: 'Home' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Search sessions' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Inbox' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'New session' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Source Control' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Artifacts' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Vanta Graph/ })).toBeNull();
    expect(screen.getAllByRole('button', { name: /Crew/ }).length).toBeGreaterThan(0);
    // The search field opens from the Search sessions nav row.
    await user.click(within(nav).getByRole('button', { name: 'Search sessions' }));
    expect(screen.getByRole('searchbox', { name: 'Search sessions' })).toBeInTheDocument();
    expect(container.querySelector('.haw-rail-scroll')).not.toBeNull();
    expect(container.querySelector('.haw-new-conversation')).toBeNull();
    expect(container.querySelector('.haw-rail-float-settings')).not.toBeNull();
    expect(container.querySelector('.haw-rail-float-new')).not.toBeNull();
    expect(screen.getByText('History')).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: /^(Project sessions|Chat threads|Rooms)$/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Close sidebar' }));
    expect(workspace).not.toHaveClass('is-rail-page-open');
    expect(screen.getByRole('button', { name: 'Open sidebar' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );
  });

  it('selects a session from the home rail page back to the conversation', async () => {
    setViewport(390);
    conversations.current = [item('t1', 'Fix login')];
    useAgentWindowStore.setState({ view: 'home', openConversationId: null });
    const { container } = renderWorkspace();
    const user = userEvent.setup();

    const workspace = container.querySelector('.haw-workspace');
    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    expect(workspace).toHaveClass('is-rail-page-open');
    expect(screen.getByText('History')).toBeInTheDocument();
    expect(container.querySelector('.haw-rail-project-group')).toBeNull();
    await user.click(screen.getByRole('button', { name: /^Fix login/ }));
    expect(workspace).not.toHaveClass('is-rail-page-open');
    expect(useAgentWindowStore.getState()).toMatchObject({
      view: 'conversation',
      openConversationId: 't1',
    });
    expect(screen.queryByRole('button', { name: 'Back to sessions' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Open sidebar' })).toBeInTheDocument();
    expect(screen.getByTestId('canvas')).toBeInTheDocument();
  });

  it('hides the session list in the narrow rail page while a conversation is open', async () => {
    setViewport(390);
    conversations.current = [item('t1', 'Fix login')];
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't0' });
    const { container } = renderWorkspace();
    const user = userEvent.setup();

    const workspace = container.querySelector('.haw-workspace');
    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    expect(workspace).toHaveClass('is-rail-page-open');

    // Nav + Crew + floating actions only: no search, no session rows, no scroll list.
    const nav = screen.getByRole('navigation', { name: 'Workspace views' });
    expect(within(nav).getByRole('button', { name: 'Home' })).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /Crew/ }).length).toBeGreaterThan(0);
    expect(screen.queryByRole('searchbox', { name: 'Search sessions' })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Fix login/ })).toBeNull();
    expect(container.querySelector('.haw-rail-scroll')).toBeNull();
    await user.click(within(nav).getByRole('button', { name: 'Search sessions' }));
    await user.type(screen.getByRole('searchbox'), 'login');
    expect(screen.getByRole('button', { name: /^Fix login/ })).toBeVisible();
    await user.keyboard('{Escape}');
    expect(container.querySelector('.haw-rail-scroll')).toBeNull();
    expect(container.querySelector('.haw-rail-float-settings')).not.toBeNull();
    expect(container.querySelector('.haw-rail-float-new')).not.toBeNull();

    const newPill = container.querySelector('.haw-rail-float-new');
    expect(newPill?.querySelector('.haw-rail-float-new-label')?.textContent).toBe('New');
    await user.click(newPill!);
    expect(useAgentWindowStore.getState()).toMatchObject({ view: 'home', composeOpen: true });

    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    expect(workspace).toHaveClass('is-rail-page-open');
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    expect(useAgentWindowStore.getState().settingsOpen).toBe(true);
  });

  it('shows a readable empty state on the narrow home rail page', async () => {
    setViewport(390);
    conversations.current = [];
    useAgentWindowStore.setState({ view: 'home', openConversationId: null });
    renderWorkspace();
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    expect(screen.getByText('No history yet')).toBeInTheDocument();
    expect(screen.getByText('Start one from home.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Search sessions' }));
    expect(screen.getByRole('searchbox', { name: 'Search sessions' })).toBeInTheDocument();
  });

  it('opens Crew management from the narrow rail page', async () => {
    setViewport(390);
    renderWorkspace();
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    await user.click(screen.getByRole('button', { name: 'Manage crew' }));
    expect(await screen.findByRole('dialog', { name: 'Crew' })).toBeInTheDocument();
  });

  it('opens Dashboard from the narrow rail nav item and closes the rail page', async () => {
    setViewport(390);
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't0' });
    renderWorkspace();
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    const dashboardItem = within(screen.getByRole('navigation', { name: 'Workspace views' })).getByRole('button', { name: 'Home' });
    expect(dashboardItem).toHaveClass('haw-rail-navitem');
    await user.click(dashboardItem);

    expect(useAgentWindowStore.getState().view).toBe('dashboard');
    expect(screen.getByTestId('canvas')).toBeInTheDocument();
  });

  it('moves focus into the page and returns it to the toggle on Escape', async () => {
    setViewport(390);
    renderWorkspace();
    const user = userEvent.setup();

    const toggle = screen.getByRole('button', { name: 'Open sidebar' });
    await user.click(toggle);
    expect(document.activeElement).toBe(document.getElementById('haru-agent-rail-page'));

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByRole('button', { name: 'Open sidebar' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );
    expect(document.activeElement).toBe(toggle);
  });

  it('collapses the desktop rail from the persisted railCollapsed pref', () => {
    setViewport(DESKTOP_WIDTH);
    useAgentPrefs.setState({ railCollapsed: true });
    const { container } = renderWorkspace();
    const workspace = container.querySelector('.haw-workspace');
    const shell = container.querySelector('.haw-rail-shell');
    fireEvent.pointerMove?.(workspace!, { clientX: 4, pointerType: 'mouse' });
    expect(shell).toHaveClass('is-collapsed');
    expect(shell).toHaveClass('is-peeking');
    expect(shell).not.toHaveAttribute('aria-hidden');
    fireEvent.pointerLeave(shell!);
    expect(shell).not.toHaveClass('is-peeking');
    expect(shell).toHaveAttribute('aria-hidden', 'true');
  });

  it('drops the whole menubar on narrow widths but keeps the drag strip and floating toggle', () => {
    setViewport(390);
    const narrowRender = render(<Chrome />);
    expect(narrowRender.container.querySelector('.haru-agent-menubar')).toBeNull();
    expect(narrowRender.container.querySelector('.haru-agent-chrome')).toBeNull();
    expect(narrowRender.container.querySelector('.haru-window-controls')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Minimize' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Home' })).toBeNull();
    const strip = narrowRender.container.querySelector('.haru-agent-narrow-drag-strip');
    expect(strip).not.toBeNull();
    expect(strip).toHaveAttribute('data-tauri-drag-region');
    expect(screen.getByRole('button', { name: 'Open sidebar' })).toBeInTheDocument();
    narrowRender.unmount();

    setViewport(DESKTOP_WIDTH);
    const desktopRender = render(<Chrome />);
    // Desktop keeps the menubar drag region and native window controls, with
    // no Home icon or sidebar toggle.
    expect(desktopRender.container.querySelector('.haru-agent-menubar')).not.toBeNull();
    expect(desktopRender.container.querySelector('.haru-window-controls')).not.toBeNull();
    expect(screen.queryByRole('button', { name: 'Home' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Hide sidebar' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Minimize' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Maximize' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Close' })).toBeInTheDocument();
  });

  it('keeps the new primary nav and Crew section on narrow without old nav entries', async () => {
    setViewport(390);
    renderWorkspace();
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Open sidebar' }));
    const nav = screen.getByRole('navigation', { name: 'Workspace views' });
    expect(within(nav).getByRole('button', { name: 'Home' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Search sessions' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Inbox' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'New session' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Source Control' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'Artifacts' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: /^Crew/ })).toBeInTheDocument();
    expect(within(nav).queryByRole('button', { name: /^Vanta Graph/ })).toBeNull();
    expect(screen.getAllByRole('button', { name: /Crew/ }).length).toBeGreaterThan(0);
  });
});
