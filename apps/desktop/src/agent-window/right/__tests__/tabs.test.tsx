import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import RightPanel from '../RightPanel';
import type { ConversationItem } from '../../conversations/useConversations';
import type { RightPanelKind } from '../types';

vi.mock('../../review/ReviewPanel', () => ({
  default: ({ embedded }: { embedded?: boolean }) => (
    <div data-testid="review-body">{embedded ? 'embedded review' : 'standalone review'}</div>
  ),
}));
vi.mock('../BrowserPanel', () => ({ default: () => <div data-testid="browser-body">browser</div> }));
vi.mock('../FilePanel', () => ({ default: () => <div data-testid="file-body">files</div> }));
vi.mock('../TerminalPanel', () => ({ default: () => <div data-testid="terminal-body">terminal</div> }));
vi.mock('../GraphPanel', () => ({
  default: ({ dir }: { dir: string }) => <div data-testid="graph-body">graph {dir}</div>,
}));
vi.mock('../CheckoutGitPanel', () => ({
  default: ({ root }: { root: string }) => <div data-testid="git-body">{root}</div>,
}));
vi.mock('../../supervision/SupervisorPanel', () => ({
  default: ({ projectDir }: { projectDir: string | null }) => (
    <div data-testid="supervisor-body">supervisor {projectDir}</div>
  ),
}));
vi.mock('../ComponentCanvas', () => ({
  default: ({ root }: { root: string }) => <div data-testid="canvas-body">canvas {root}</div>,
}));
vi.mock('../../../components/sftp/SftpBrowser', () => ({
  default: ({ projectDir }: { projectDir?: string | null }) => (
    <div data-testid="sftp-body" data-project={projectDir ?? ''}>
      sftp {projectDir ?? ''}
    </div>
  ),
}));

const conversation: ConversationItem = {
  sessionId: 's1',
  threadId: 't1',
  sessionIds: ['s1'],
  dir: 'C:/project',
  title: 'Tabs',
  status: 'idle',
  startedAtMs: 1,
  running: false,
};

/** The launcher shows open cards and the full surface list; the row is the
 * canonical surface, so select it by its row class rather than by name (the
 * Open cards reuse the same labels). */
function launcherRow(name: string): HTMLButtonElement {
  const row = [...document.querySelectorAll<HTMLButtonElement>('.haw-right-launcher-row')].find(
    (button) => button.getAttribute('aria-label') === name,
  );
  if (!row) throw new Error(`No launcher row for ${name}`);
  return row;
}

/** Controlled host: the real app keeps tabs in the agent store so they survive
 * thread switches. The tests exercise the panel contract with the same split. */
function PanelHarness({
  initialTab = 'review',
  worktree = null,
  onClose = vi.fn(),
}: {
  initialTab?: RightPanelKind;
  worktree?: string | null;
  onClose?: () => void;
}) {
  const [tabs, setTabs] = useState<RightPanelKind[]>([initialTab]);
  const [active, setActive] = useState<RightPanelKind>(initialTab);
  const [recent, setRecent] = useState<RightPanelKind[]>([]);

  const open = (kind: RightPanelKind) => {
    setTabs((prev) => (prev.includes(kind) ? prev : [...prev, kind]));
    setActive(kind);
  };
  const close = (kind: RightPanelKind) => {
    setRecent((prev) => [kind, ...prev.filter((item) => item !== kind)].slice(0, 4));
    setTabs((prev) => {
      const next = prev.filter((item) => item !== kind);
      if (next.length === 0) {
        onClose();
        return [];
      }
      if (active === kind) setActive(next[next.length - 1]);
      return next;
    });
  };

  return (
    <RightPanel
      conversation={conversation}
      worktree={worktree}
      commands={[]}
      tabs={tabs}
      active={active}
      recentlyClosed={recent}
      onOpenTab={open}
      onCloseTab={close}
      onActivateTab={setActive}
      onClose={onClose}
      onSendComments={() => {}}
      onOpenInIde={() => {}}
    />
  );
}

function setup(onClose = vi.fn()) {
  render(<PanelHarness onClose={onClose} />);
  return { onClose };
}

describe('RightPanel tabs', () => {
  it('opens with Review embedded and adds a tab from the launcher', async () => {
    setup();
    expect(screen.getByTestId('review-body')).toHaveTextContent('embedded review');

    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(launcherRow('Terminal'));

    await waitFor(() => expect(screen.getByTestId('terminal-body')).toBeInTheDocument());
    expect(screen.getByRole('tab', { name: 'Terminal' })).toHaveAttribute('aria-selected', 'true');
  });

  it('opens the launcher over the body without unmounting the surface', () => {
    setup();
    fireEvent.click(screen.getByTitle('New tab'));
    // Keep-alive: the review body stays mounted (and keeps its scroll/fetch)
    // while the launcher covers it, so closing the launcher restores the same
    // instance instead of rebuilding it.
    expect(screen.getByTestId('review-body')).not.toBeVisible();
    expect(screen.getByText('Open a surface, or search for one')).toBeInTheDocument();
    expect(screen.getByLabelText('Search surfaces')).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText('Close new tab'));
    expect(screen.getByTestId('review-body')).toBeVisible();
  });

  it('keeps every open surface mounted while another tab is active', async () => {
    setup();
    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(launcherRow('Terminal'));
    await waitFor(() => expect(screen.getByTestId('terminal-body')).toBeVisible());

    // Review is still mounted, only hidden: switching tabs must not tear down
    // a browser page, a file search or a canvas selection.
    expect(screen.getByTestId('review-body')).toBeInTheDocument();
    expect(screen.getByTestId('review-body')).not.toBeVisible();

    fireEvent.click(screen.getByRole('tab', { name: 'Review' }));
    expect(screen.getByTestId('review-body')).toBeVisible();
    expect(screen.getByTestId('terminal-body')).toBeInTheDocument();
    expect(screen.getByTestId('terminal-body')).not.toBeVisible();
  });

  it('closes a tab and collapses the pane when the last one goes', async () => {
    const { onClose } = setup();

    fireEvent.click(screen.getByLabelText('Close Review'));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it('keeps the pane open when one of several tabs closes', async () => {
    const { onClose } = setup();

    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(screen.getByRole('button', { name: 'Browser' }));
    await waitFor(() => expect(screen.getByTestId('browser-body')).toBeInTheDocument());

    fireEvent.click(screen.getByLabelText('Close Browser'));
    await waitFor(() => expect(screen.queryByTestId('browser-body')).not.toBeInTheDocument());
    expect(screen.getByTestId('review-body')).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it('offers nine workspace surfaces and opens Supervisor', async () => {
    setup();
    fireEvent.click(screen.getByTitle('New tab'));
    expect(document.querySelectorAll('.haw-right-launcher-row')).toHaveLength(9);
    fireEvent.click(screen.getByRole('button', { name: 'Supervisor' }));
    expect(await screen.findByTestId('supervisor-body')).toHaveTextContent('supervisor C:/project');
  });

  it('opens the shared SFTP browser from the launcher', async () => {
    setup();
    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(launcherRow('Server files'));
    expect(await screen.findByTestId('sftp-body')).toHaveTextContent('sftp');
    expect(screen.getByRole('tab', { name: 'Server files' })).toHaveAttribute('aria-selected', 'true');
  });

  it('scopes SFTP profiles to the project root, not the thread worktree', async () => {
    render(<PanelHarness worktree="C:/project/.haru/worktrees/t1" />);
    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(launcherRow('Server files'));

    const body = await screen.findByTestId('sftp-body');
    expect(body).toHaveAttribute('data-project', 'C:/project');
  });

  it('opens the Canvas against the project root', async () => {
    setup();
    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(screen.getByRole('button', { name: 'Canvas' }));
    expect(await screen.findByTestId('canvas-body')).toHaveTextContent('canvas C:/project');
  });

  it('opens the Graph tab against the project root, not the worktree', async () => {
    render(<PanelHarness worktree={'C:/project/.haru/worktrees/t1'} />);

    fireEvent.click(screen.getByTitle('New tab'));
    fireEvent.click(screen.getByRole('button', { name: 'Graph' }));

    const body = await screen.findByTestId('graph-body');
    expect(body).toHaveTextContent('graph C:/project');
    expect(screen.getByRole('tab', { name: 'Graph' })).toHaveAttribute('aria-selected', 'true');
  });

  it('uses the conversation checkout for Git and updates it when the worktree changes', () => {
    const { rerender } = render(<PanelHarness initialTab="git" worktree={null} />);
    expect(screen.getByTestId('git-body')).toHaveTextContent('C:/project');
    rerender(<PanelHarness initialTab="git" worktree="C:/worktrees/t1" />);
    expect(screen.getByTestId('git-body')).toHaveTextContent('C:/worktrees/t1');
  });
});

