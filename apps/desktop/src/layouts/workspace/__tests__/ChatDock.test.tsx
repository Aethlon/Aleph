import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import ChatDock, { type ChatDockSurface } from '../ChatDock';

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

function DockHarness({
  initial = 'sftp',
  onClose = vi.fn(),
  onOpenInIde,
}: {
  initial?: ChatDockSurface;
  onClose?: () => void;
  onOpenInIde?: (path: string) => void;
}) {
  const [active, setActive] = useState<ChatDockSurface>(initial);
  return (
    <ChatDock
      open
      active={active}
      onActiveChange={setActive}
      onClose={onClose}
      projectDir="C:/fixture-project"
      onOpenInIde={onOpenInIde}
    />
  );
}

describe('ChatDock', () => {
  it('mounts Files and Server files as real tabs', () => {
    render(<DockHarness />);

    expect(screen.getByRole('region', { name: 'Workspace dock' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Files' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Server files' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('shared-sftp')).toHaveAttribute('data-variant', 'dock');
    expect(screen.getByTestId('shared-sftp')).toHaveAttribute('data-project', 'C:/fixture-project');
  });

  it('switches to the shared Files preview and hands a file to the IDE', () => {
    const onOpenInIde = vi.fn();
    render(<DockHarness onOpenInIde={onOpenInIde} />);

    fireEvent.click(screen.getByRole('tab', { name: 'Files' }));
    expect(screen.getByRole('tab', { name: 'Files' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('shared-files')).toHaveAttribute('data-root', 'C:/fixture-project');
    expect(screen.queryByTestId('shared-sftp')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Open fixture' }));
    expect(onOpenInIde).toHaveBeenCalledWith('src/fixture.ts');
  });

  it('closes from its own control', () => {
    const onClose = vi.fn();
    render(<DockHarness onClose={onClose} />);

    fireEvent.click(screen.getByRole('button', { name: 'Close workspace dock' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('renders nothing while closed', () => {
    render(
      <ChatDock open={false} active="sftp" onActiveChange={() => {}} onClose={() => {}} />,
    );
    expect(screen.queryByRole('region', { name: 'Workspace dock' })).toBeNull();
    expect(screen.queryByTestId('shared-sftp')).toBeNull();
  });
});
