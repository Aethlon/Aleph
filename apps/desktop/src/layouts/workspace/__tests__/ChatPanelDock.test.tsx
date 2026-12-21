import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import ChatPanel from '../ChatPanel';
import { useStore } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';

vi.mock('../../../components/agentic/thread/ThreadTranscript', () => ({
  default: () => <div data-testid="message-list">messages</div>,
}));

vi.mock('../../../lib/agent/thread/useCanonicalThread', () => ({
  useCanonicalThread: () => ({
    projectDir: 'C:/fixture-project',
    threadId: null,
    thread: null,
    threads: [],
    messages: [],
    lastUserPrompt: '',
    liveText: '',
    liveTool: null,
    queue: [],
    running: false,
    busy: false,
    loading: false,
    error: null,
    unavailable: false,
    draftKey: 'home:C:/fixture-project',
    selectThread: vi.fn(),
    startNewThread: vi.fn(),
    send: vi.fn().mockResolvedValue({ ok: true, status: 'started' }),
    steer: vi.fn(),
    stop: vi.fn(),
    cancelQueued: vi.fn(),
    refresh: vi.fn(),
  }),
}));

vi.mock('../../../components/agentic/CommandInputWidget', () => ({
  default: () => <div data-testid="composer">composer</div>,
}));

vi.mock('../../../components/PlanReview', () => ({
  PlanReview: () => <div data-testid="plan-review" />,
}));

vi.mock('../../../components/panels/RequirementsWizard', () => ({
  RequirementsWizard: () => <div data-testid="requirements-wizard" />,
}));

vi.mock('../../../components/sftp/SftpBrowser', () => ({
  default: ({ variant, projectDir }: { variant?: string; projectDir?: string | null }) => (
    <div data-testid="shared-sftp" data-variant={variant} data-project={projectDir ?? ''}>
      shared sftp
    </div>
  ),
}));

vi.mock('../../../agent-window/right/FilePanel', () => ({
  default: ({ root, onOpenInIde }: { root: string; onOpenInIde?: (path: string) => void }) => (
    <div data-testid="shared-files" data-root={root}>
      shared files
      <button type="button" onClick={() => onOpenInIde?.('src/fixture.ts')}>
        Open fixture
      </button>
    </div>
  ),
}));

beforeEach(() => {
  useStore.setState({
    currentDir: 'C:/fixture-project',
    pilotChatBusy: false,
    pilotChatHistory: [],
    activeExecutionPlan: null,
  });
  useHaruStore.setState({ currentProject: null });
});

afterEach(() => {
  vi.restoreAllMocks();
});

function renderPanel() {
  return render(<ChatPanel input="" setInput={() => {}} onSubmit={async () => {}} />);
}

describe('ChatPanel workspace dock', () => {
  it('opens the shared SFTP surface from the chat header without hiding the thread', () => {
    renderPanel();

    expect(screen.getByTestId('message-list')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Server files (SFTP)' }));

    expect(screen.getByRole('region', { name: 'Workspace dock' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Server files' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('shared-sftp')).toHaveAttribute('data-variant', 'dock');
    expect(screen.getByTestId('shared-sftp')).toHaveAttribute('data-project', 'C:/fixture-project');
    expect(screen.getByTestId('message-list')).toBeInTheDocument();
    expect(screen.getByTestId('composer')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Hide server files' })).toBeInTheDocument();
  });

  it('closes from the dock control and reopens with the chat shortcut', async () => {
    renderPanel();

    fireEvent.click(screen.getByRole('button', { name: 'Server files (SFTP)' }));
    fireEvent.click(screen.getByRole('button', { name: 'Close workspace dock' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Workspace dock' })).toBeNull());

    fireEvent.keyDown(window, { key: 'f', ctrlKey: true, altKey: true });
    expect(await screen.findByRole('region', { name: 'Workspace dock' })).toBeInTheDocument();
  });

  it('opens the shared Files preview from the shell event and hands it to the IDE editor', async () => {
    const openFile = vi
      .spyOn(useStore.getState(), 'openFile')
      .mockImplementation(async () => {});
    renderPanel();

    act(() => {
      window.dispatchEvent(new CustomEvent('haru:open-chat-files'));
    });

    expect(await screen.findByTestId('shared-files')).toHaveAttribute('data-root', 'C:/fixture-project');
    expect(screen.getByRole('tab', { name: 'Files' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByTestId('shared-sftp')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Open fixture' }));
    expect(openFile).toHaveBeenCalledWith('src/fixture.ts');
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Workspace dock' })).toBeNull());
  });

  it('opens Server files from the shell event used by the titlebar / command palette', async () => {
    renderPanel();

    act(() => {
      window.dispatchEvent(new CustomEvent('haru:open-chat-dock'));
    });
    expect(await screen.findByRole('region', { name: 'Workspace dock' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Server files' })).toHaveAttribute('aria-selected', 'true');
  });
});
