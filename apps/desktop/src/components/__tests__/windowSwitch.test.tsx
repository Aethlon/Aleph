import { describe, expect, it, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const mocks = vi.hoisted(() => ({
  openMainWindow: vi.fn(),
  openAgentWindow: vi.fn(),
  openProjectInMainWindow: vi.fn(),
}));

vi.mock('../../lib/windowAgent', () => ({
  openMainWindow: mocks.openMainWindow,
  openAgentWindow: mocks.openAgentWindow,
  openProjectInMainWindow: mocks.openProjectInMainWindow,
}));

import WindowSwitch from '../WindowSwitch';

beforeEach(() => {
  mocks.openMainWindow.mockReset().mockResolvedValue(true);
  mocks.openAgentWindow.mockReset().mockResolvedValue(true);
  mocks.openProjectInMainWindow.mockReset().mockResolvedValue(true);
});

describe('WindowSwitch', () => {
  it('opens the IDE window from the agent window', async () => {
    const user = userEvent.setup();

    render(<WindowSwitch current="agent" />);

    expect(screen.getByRole('group', { name: 'Switch window' })).toBeInTheDocument();
    const current = screen.getByTitle('Current window: Agent');
    expect(current).toHaveAttribute('aria-current', 'page');
    expect(current.tagName).toBe('SPAN');

    await user.click(screen.getByRole('button', { name: 'Switch to the IDE' }));

    expect(mocks.openMainWindow).toHaveBeenCalledTimes(1);
    expect(mocks.openProjectInMainWindow).not.toHaveBeenCalled();
    expect(mocks.openAgentWindow).not.toHaveBeenCalled();
  });

  it('hands the open project to an empty IDE window', async () => {
    const user = userEvent.setup();
    const project = { dir: 'C:/work/haru', worktree: 'C:/work/haru-wt' };

    render(<WindowSwitch current="agent" ideProject={project} />);
    await user.click(screen.getByRole('button', { name: 'Switch to the IDE' }));

    expect(mocks.openProjectInMainWindow).toHaveBeenCalledTimes(1);
    expect(mocks.openProjectInMainWindow).toHaveBeenCalledWith({ ...project, ifEmpty: true });
    expect(mocks.openMainWindow).not.toHaveBeenCalled();
  });

  it('opens the agent window from the IDE window', async () => {
    const user = userEvent.setup();

    render(<WindowSwitch current="ide" />);

    expect(screen.getByTitle('Current window: IDE')).toHaveAttribute('aria-current', 'page');
    const target = screen.getByRole('button', { name: 'Switch to the agent window' });
    target.focus();
    await user.keyboard('{Enter}');

    expect(mocks.openAgentWindow).toHaveBeenCalledTimes(1);
    expect(mocks.openMainWindow).not.toHaveBeenCalled();
  });

  it('reports an IDE launch failure through the host callback', async () => {
    const user = userEvent.setup();
    const onError = vi.fn();
    mocks.openMainWindow.mockResolvedValue(false);

    render(<WindowSwitch current="agent" onError={onError} />);
    await user.click(screen.getByRole('button', { name: 'Switch to the IDE' }));

    expect(onError).toHaveBeenCalledWith('Could not open the IDE window.');
  });

  it('reports an agent launch failure through the host callback', async () => {
    const user = userEvent.setup();
    const onError = vi.fn();
    mocks.openAgentWindow.mockResolvedValue(false);

    render(<WindowSwitch current="ide" onError={onError} />);
    await user.click(screen.getByRole('button', { name: 'Switch to the agent window' }));

    expect(onError).toHaveBeenCalledWith('Could not open the agent window.');
  });
});
